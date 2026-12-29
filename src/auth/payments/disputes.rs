use super::*;

#[derive(Deserialize)]
struct Remote {
    id: String,
    payment_intent: Option<String>,
    currency: String,
    amount: i64,
    reason: String,
    status: String,
    livemode: bool,
    evidence_details: Option<Evidence>,
}

#[derive(Deserialize)]
struct Evidence {
    due_by: Option<i64>,
}

pub(super) async fn ingest(
    db: &PgPool,
    event: &str,
    kind: &str,
    created: Option<i64>,
    object: Value,
) -> Result<()> {
    let input: Remote = serde_json::from_value(object).map_err(|_| bad())?;
    let Some(intent) = input.payment_intent else {
        return Ok(());
    };
    if input.livemode != stripe::livemode()
        || input.amount <= 0
        || input.currency != "cad"
        || !input.id.strip_prefix("du_").is_some_and(|id| {
            !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        || !stripe::intent_id(&intent)
        || !matches!(
            input.status.as_str(),
            "needs_response"
                | "under_review"
                | "won"
                | "lost"
                | "warning_needs_response"
                | "warning_under_review"
                | "warning_closed"
                | "prevented"
                | "appeal_needs_response"
                | "appeal_under_review"
        )
    {
        return Err(bad());
    }
    let reason = addresses::clean(&input.reason, 100, false)?;
    let timestamp = created
        .and_then(|value| DateTime::from_timestamp(value, 0))
        .ok_or_else(bad)?;
    let due = input
        .evidence_details
        .and_then(|v| v.due_by)
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0));
    let mut tx = db.begin().await?;
    let order: Option<Uuid> = sqlx::query_scalar(
        "SELECT order_id FROM commerce_payables WHERE stripe_intent=$1 AND status='paid'",
    )
    .bind(&intent)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(order) = order else {
        // Keep events delivered before the signed invoice imports its payment allocation.
        studio::cost::policy_lock(&mut tx).await?;
        sqlx::query(
            "INSERT INTO stripe_subscription_dispute_events(event_id,event_type,payment_intent,dispute_id,provider_created_at,status,amount_cents,reason,evidence_due_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING",
        ).bind(event).bind(kind).bind(intent).bind(input.id).bind(timestamp).bind(input.status)
            .bind(input.amount).bind(reason).bind(due).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(());
    };
    if locked_order(&mut tx, order, None).await?.total_cents < input.amount {
        return Err(bad());
    }
    sqlx::query(
        "INSERT INTO stripe_order_dispute_events(event_id,event_type,order_id,dispute_id,provider_created_at,status,amount_cents,reason,evidence_due_at)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING",
    ).bind(event).bind(kind).bind(order).bind(input.id).bind(timestamp).bind(input.status).bind(input.amount)
        .bind(reason).bind(due).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

async fn list(State(db): State<PgPool>, h: HeaderMap, Path(order): Path<Uuid>) -> Result<Response> {
    staff::permission(&db, &h, "payments.reconcile").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(d ORDER BY d.provider_created_at DESC,d.dispute_id),'[]')::text
         FROM stripe_order_disputes d WHERE d.order_id=$1",
    )
    .bind(order)
    .fetch_one(&db)
    .await?;
    Ok(private(serde_json::from_str(&raw).map_err(|_| bad())?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route("/api/admin/orders/{order}/stripe/disputes", get(list))
}

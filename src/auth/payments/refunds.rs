use super::*;

#[derive(FromRow)]
pub(super) struct Refund {
    pub id: Uuid,
    pub order_id: Uuid,
    pub amount_cents: i64,
    pub method: String,
    pub status: String,
    pub stripe_refund: Option<String>,
    pub created_at: DateTime<Utc>,
    reason: String,
    request_id: Option<Uuid>,
    allocation: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct RemoteRefund {
    pub id: String,
    pub payment_intent: String,
    pub amount: i64,
    pub currency: String,
    pub status: String,
    pub metadata: RefundMetadata,
}
#[derive(Deserialize)]
pub(super) struct RefundMetadata {
    pub ravan_refund: Uuid,
}

pub(super) fn refund_id(value: &str) -> bool {
    value.strip_prefix("re_").is_some_and(|id| {
        !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

#[derive(Deserialize)]
pub(super) struct Input {
    key: Uuid,
    amount_cents: i64,
    reason: String,
    #[serde(alias = "cash_returned")]
    manual_returned: bool,
    #[serde(default)]
    request_id: Option<Uuid>,
    allocation: Option<refund_allocation::Selection>,
}

pub(super) async fn prepare_refund(
    db: &PgPool,
    order: Uuid,
    actor: Uuid,
    input: Input,
) -> Result<Refund> {
    let reason = input.reason.trim();
    if input.amount_cents <= 0 || reason.is_empty() || reason.len() > 500 || reason.contains('\0') {
        return Err(bad());
    }
    let allocation = input
        .allocation
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| bad())?;
    let mut tx = db.begin().await?;
    let o = locked_order(&mut tx, order, None).await?;
    if !matches!(o.status.as_str(), "paid" | "fulfilled") {
        return Err(CONFLICT);
    }
    if let Some(existing) =
        sqlx::query_as::<_, Refund>("SELECT * FROM commerce_refunds WHERE id=$1")
            .bind(input.key)
            .fetch_optional(&mut *tx)
            .await?
    {
        if existing.order_id != order
            || existing.amount_cents != input.amount_cents
            || existing.reason != reason
            || existing.request_id != input.request_id
            || existing.allocation != allocation
        {
            return Err(CONFLICT);
        }
        return Ok(existing);
    }
    if sqlx::query_scalar::<_,bool>(
        "SELECT EXISTS(SELECT 1 FROM stripe_order_disputes WHERE order_id=$1 AND status NOT IN ('won','warning_closed','prevented'))",
    ).bind(order).fetch_one(&mut *tx).await? {
        return Err(Error(StatusCode::CONFLICT,"Resolve the Stripe dispute before issuing a refund"));
    }
    if input.amount_cents > refundable_balance(&mut tx, order, o.total_cents).await? {
        return Err(CONFLICT);
    }
    if let Some(request) = input.request_id {
        let approved: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM commerce_refund_requests r
             JOIN commerce_refund_request_decisions d ON d.request_id=r.id
             WHERE r.id=$1 AND r.order_id=$2 AND d.approved_cents=$3
               AND NOT EXISTS (SELECT 1 FROM commerce_refunds f WHERE f.request_id=r.id))",
        )
        .bind(request)
        .bind(order)
        .bind(input.amount_cents)
        .fetch_one(&mut *tx)
        .await?;
        if !approved {
            return Err(CONFLICT);
        }
    }
    let scoped = refund_allocation::price(&mut tx, order, &o, input.allocation.as_ref()).await?;
    if scoped.is_some_and(|(gross, _)| gross != input.amount_cents) {
        return Err(CONFLICT);
    }
    let status = if matches!(
        o.payment_method.as_str(),
        "cash_on_collection" | "bank_transfer"
    ) {
        if !input.manual_returned {
            return Err(bad());
        }
        "succeeded"
    } else {
        if input.manual_returned {
            return Err(bad());
        }
        "initiating"
    };
    studio::design_payments::check_deposit_refund(&mut tx, order, input.amount_cents).await?;
    if scoped.is_none() {
        studio::digital_sales::hold_for_refund(&mut tx, order, input.amount_cents).await?;
    }
    studio::credit_sales::hold_for_refund(&mut tx, order, input.amount_cents).await?;
    let record = sqlx::query_as(
        "INSERT INTO commerce_refunds(id,order_id,actor,amount_cents,reason,method,status,request_id,allocation,allocated_tax_cents)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING *",
    )
    .bind(input.key)
    .bind(order)
    .bind(actor)
    .bind(input.amount_cents)
    .bind(reason)
    .bind(o.payment_method)
    .bind(status)
    .bind(input.request_id)
    .bind(allocation)
    .bind(scoped.map(|(_,tax)|tax))
    .fetch_one(&mut *tx)
    .await?;
    if status == "succeeded" {
        tax_ledger::queue_refund(&mut tx, input.key).await?;
        notifications::for_order(
            &mut tx,
            order,
            "refund_confirmed",
            format!("refund_confirmed:{}", input.key),
            "refunded",
        )
        .await?;
        promotions::revoke_if_refunded(&mut tx, order).await?;
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.refund.recorded',
        jsonb_build_object('order',$2::uuid,'refund',$3::uuid,'amount_cents',$4::bigint,'status',$5::text))")
        .bind(actor).bind(order).bind(input.key).bind(input.amount_cents).bind(status).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(record)
}

pub(super) async fn refundable_balance(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    total: i64,
) -> Result<i64> {
    let committed: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(amount_cents),0)::bigint FROM commerce_refunds
         WHERE order_id=$1 AND status NOT IN ('failed','canceled')",
    )
    .bind(order)
    .fetch_one(&mut **tx)
    .await?;
    Ok(total - committed)
}

async fn intent(db: &PgPool, order: Uuid) -> Result<String> {
    sqlx::query_scalar("SELECT stripe_intent FROM commerce_payables WHERE order_id=$1 AND status='paid' AND stripe_intent IS NOT NULL")
        .bind(order).fetch_optional(db).await?.ok_or(CONFLICT)
}

pub(super) async fn apply_refund(
    db: &PgPool,
    remote: &RemoteRefund,
    event: Option<(&str, &str)>,
) -> Result<()> {
    let mut tx = db.begin().await?;
    let id = remote.metadata.ravan_refund;
    let order: Uuid = sqlx::query_scalar("SELECT order_id FROM commerce_refunds WHERE id=$1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(MISSING)?;
    locked_order(&mut tx, order, None).await?;
    let record: Refund = sqlx::query_as("SELECT * FROM commerce_refunds WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let (payable, intent): (Uuid, String) = sqlx::query_as(
        "SELECT id,stripe_intent FROM commerce_payables WHERE order_id=$1
          AND status='paid' AND stripe_intent IS NOT NULL",
    )
    .bind(order)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(CONFLICT)?;
    if record.method != "stripe"
        || remote.payment_intent != intent
        || remote.amount != record.amount_cents
        || remote.currency != "cad"
        || !refund_id(&remote.id)
        || !matches!(
            remote.status.as_str(),
            "pending" | "requires_action" | "succeeded" | "failed" | "canceled"
        )
        || record
            .stripe_refund
            .as_ref()
            .is_some_and(|old| old != &remote.id)
    {
        return Err(GATEWAY);
    }
    if let Some((id, kind)) = event {
        let added = sqlx::query(
            "INSERT INTO payment_events(provider_event_id,event_type,payable_id,refund_id)
            VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(kind)
        .bind(payable)
        .bind(record.id)
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 0 {
            return Ok(());
        }
    }
    // Ignore responses from an earlier stage after a terminal response has been accounted for.
    if !matches!(record.status.as_str(), "succeeded" | "failed" | "canceled") {
        if matches!(remote.status.as_str(), "failed" | "canceled") {
            studio::credit_sales::release_refund_hold(&mut tx, order).await?;
            if record.allocation.is_none() {
                studio::digital_sales::release_refund_hold(&mut tx, order).await?;
            }
        }
        sqlx::query(
            "UPDATE commerce_refunds SET stripe_refund=$2,status=$3,updated_at=now() WHERE id=$1",
        )
        .bind(id)
        .bind(&remote.id)
        .bind(&remote.status)
        .execute(&mut *tx)
        .await?;
        if remote.status == "succeeded" {
            tax_ledger::queue_refund(&mut tx, id).await?;
            notifications::for_order(
                &mut tx,
                order,
                "refund_confirmed",
                format!("refund_confirmed:{id}"),
                "refunded",
            )
            .await?;
            promotions::revoke_if_refunded(&mut tx, order).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn on_webhook(db: &PgPool, object: Value, id: &str, kind: &str) -> Result<()> {
    if object.pointer("/metadata/ravan_refund").is_none() {
        return Ok(());
    }
    let remote_id = object["id"].as_str().ok_or_else(bad)?;
    let remote = stripe::Stripe::configured()
        .ok_or(OFFLINE)?
        .retrieve_refund(remote_id)
        .await?;
    match apply_refund(db, &remote, Some((id, kind))).await {
        Err(Error(StatusCode::NOT_FOUND, _)) => Ok(()),
        result => result,
    }
}

async fn initiate(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(input): Json<Input>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.refund").await?;
    let method: String =
        sqlx::query_scalar("SELECT payment_method FROM commerce_orders WHERE id=$1")
            .bind(order)
            .fetch_optional(&db)
            .await?
            .ok_or(MISSING)?;
    let gateway = if method == "stripe" {
        Some(stripe::Stripe::configured().ok_or(OFFLINE)?)
    } else {
        None
    };
    let r = prepare_refund(&db, order, actor, input).await?;
    if let Some(gateway) = gateway {
        let remote = if let Some(id) = &r.stripe_refund {
            gateway.retrieve_refund(id).await?
        } else {
            if r.created_at + chrono::Duration::hours(23) <= Utc::now() {
                return Err(CONFLICT);
            }
            gateway.refund(&r, &intent(&db, order).await?).await?
        };
        if remote.metadata.ravan_refund != r.id {
            return Err(GATEWAY);
        }
        apply_refund(&db, &remote, None).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ReconcileRefund {
    provider_refund: Option<String>,
}

async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<ReconcileRefund>,
) -> Result<StatusCode> {
    origin(&h)?;
    staff::permission(&db, &h, "payments.reconcile").await?;
    let r: Refund = sqlx::query_as(
        "SELECT * FROM commerce_refunds WHERE order_id=$1 AND id=$2 AND method='stripe'",
    )
    .bind(order)
    .bind(id)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    let remote_id = input
        .provider_refund
        .as_deref()
        .or(r.stripe_refund.as_deref())
        .ok_or(CONFLICT)?;
    let remote = stripe::Stripe::configured()
        .ok_or(OFFLINE)?
        .retrieve_refund(remote_id)
        .await?;
    if remote.metadata.ravan_refund != r.id {
        return Err(GATEWAY);
    }
    apply_refund(&db, &remote, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn history(db: &PgPool, order: Uuid, staff: bool) -> Result<Value> {
    let rows:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY r.created_at DESC),'[]')::text
        FROM (SELECT id,amount_cents,method,status,created_at,allocation,allocated_tax_cents,CASE WHEN $2 THEN stripe_refund END AS stripe_refund
              FROM commerce_refunds WHERE order_id=$1
              ORDER BY created_at DESC LIMIT 100) r").bind(order).bind(staff).fetch_one(db).await?;
    serde_json::from_str(&rows).map_err(|_| bad())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/orders/{id}/refunds", post(initiate))
        .route("/api/admin/orders/{order}/refunds/{id}", post(reconcile))
}

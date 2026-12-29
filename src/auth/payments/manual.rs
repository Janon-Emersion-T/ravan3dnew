use super::*;

#[derive(Deserialize)]
struct Receipt {
    id: Uuid,
    amount_cents: i64,
    reference: String,
}

#[derive(Deserialize)]
struct Reversal {
    reason: String,
}

const UNAVAILABLE: Error = Error(
    StatusCode::CONFLICT,
    "Review the outstanding balance and payment reference",
);

async fn verifier(db: &PgPool, h: &HeaderMap) -> Result<Uuid> {
    origin(h)?;
    staff::permission(db, h, "orders.manage").await?;
    staff::permission(db, h, "payments.confirm").await
}

pub(in crate::auth) async fn received(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT received_cents FROM commerce_manual_payment_totals WHERE order_id=$1",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(0))
}

async fn record(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Receipt>,
) -> Result<StatusCode> {
    let actor = verifier(&db, &h).await?;
    let reference = addresses::clean(&input.reference, 120, false)?;
    if input.amount_cents <= 0 {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let order = locked_order(&mut tx, id, None).await?;
    let prior: Option<bool> = sqlx::query_scalar(
        "SELECT order_id=$2 AND actor=$3 AND amount_cents=$4 AND reference=$5
         FROM commerce_manual_receipts WHERE id=$1",
    )
    .bind(input.id)
    .bind(id)
    .bind(actor)
    .bind(input.amount_cents)
    .bind(&reference)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = prior {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(UNAVAILABLE)
        };
    }
    let already = received(&mut tx, id).await?;
    if order.status != "awaiting_payment"
        || !matches!(
            order.payment_method.as_str(),
            "cash_on_collection" | "bank_transfer"
        )
        || (already == 0 && order.expires_at <= Utc::now())
        || input.amount_cents > order.total_cents - already
    {
        return Err(UNAVAILABLE);
    }
    let saved = sqlx::query(
        "INSERT INTO commerce_manual_receipts(id,order_id,actor,method,amount_cents,reference)
         VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
    )
    .bind(input.id)
    .bind(id)
    .bind(actor)
    .bind(order.payment_method)
    .bind(input.amount_cents)
    .bind(reference)
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() != 1 {
        return Err(UNAVAILABLE);
    }
    if already + input.amount_cents == order.total_cents {
        orders::set_status(&mut tx, id, "paid", Some(actor)).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reverse(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((id, receipt)): Path<(Uuid, Uuid)>,
    Json(input): Json<Reversal>,
) -> Result<StatusCode> {
    let actor = verifier(&db, &h).await?;
    let reason = addresses::clean(&input.reason, 500, false)?;
    let mut tx = db.begin().await?;
    let order = locked_order(&mut tx, id, None).await?;
    let prior: Option<bool> = sqlx::query_scalar(
        "SELECT x.actor=$3 AND x.reason=$4 FROM commerce_manual_receipt_reversals x
         JOIN commerce_manual_receipts r ON r.id=x.receipt_id
         WHERE r.id=$1 AND r.order_id=$2",
    )
    .bind(receipt)
    .bind(id)
    .bind(actor)
    .bind(&reason)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = prior {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(UNAVAILABLE)
        };
    }
    if order.status != "awaiting_payment" {
        return Err(UNAVAILABLE);
    }
    let saved = sqlx::query(
        "INSERT INTO commerce_manual_receipt_reversals(receipt_id,actor,reason)
         SELECT id,$3,$4 FROM commerce_manual_receipts WHERE id=$1 AND order_id=$2",
    )
    .bind(receipt)
    .bind(id)
    .bind(actor)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() != 1 {
        return Err(MISSING);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/orders/{id}/manual-receipts", post(record))
        .route(
            "/api/admin/orders/{id}/manual-receipts/{receipt}/reverse",
            post(reverse),
        )
}

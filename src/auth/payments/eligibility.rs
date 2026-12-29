use super::*;
use axum::routing::delete;

const RESTRICTED: Error = Error(
    StatusCode::CONFLICT,
    "This payment method is unavailable for this order",
);

#[derive(Deserialize)]
struct Restriction {
    id: Uuid,
    method: String,
    delivery_method: Option<String>,
    line_origin: Option<String>,
    category_id: Option<Uuid>,
    customer_id: Option<Uuid>,
    order_id: Option<Uuid>,
    tier_id: Option<Uuid>,
    min_cents: Option<i64>,
    max_cents: Option<i64>,
    includes_digital: Option<bool>,
    reason: String,
}

pub(in crate::auth) async fn require(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    method: Option<&str>,
) -> Result<()> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT total_cents=0 OR commerce_payment_allowed(id,$2) FROM commerce_orders WHERE id=$1",
    )
    .bind(order)
    .bind(method)
    .fetch_one(&mut **tx)
    .await?;
    if !allowed {
        return Err(RESTRICTED);
    }
    Ok(())
}

async fn list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "payments.configure").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(r ORDER BY r.method,r.id),'[]')::text FROM commerce_payment_restrictions r",
    ).fetch_one(&db).await?;
    Ok(private(serde_json::from_str(&raw).map_err(|_| bad())?))
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(r): Json<Restriction>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.configure").await?;
    let reason = addresses::clean(&r.reason, 500, false)?;
    if !matches!(
        r.method.as_str(),
        "stripe" | "bank_transfer" | "cash_on_collection"
    ) || r.delivery_method.as_deref().is_some_and(|v| {
        !matches!(
            v,
            "collection" | "shipping" | "studio_credits" | "studio_design" | "studio_digital"
        )
    }) || r.min_cents.is_some_and(|v| v < 0)
        || r.max_cents.is_some_and(|v| v < 0)
        || r.min_cents
            .zip(r.max_cents)
            .is_some_and(|(min, max)| min > max)
    {
        return Err(bad());
    }
    let origin = r
        .line_origin
        .as_deref()
        .map(|v| addresses::clean(v, 80, false))
        .transpose()?;
    let mut tx = db.begin().await?;
    let saved=sqlx::query(
        "INSERT INTO commerce_payment_restrictions
         (id,method,delivery_method,line_origin,category_id,customer_id,tier_id,min_cents,max_cents,includes_digital,reason,order_id)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12
         WHERE ($5::uuid IS NULL OR EXISTS(SELECT 1 FROM catalog_categories WHERE id=$5))
           AND ($6::uuid IS NULL OR EXISTS(SELECT 1 FROM users WHERE id=$6))
           AND ($7::uuid IS NULL OR EXISTS(SELECT 1 FROM membership_tiers WHERE id=$7))
           AND ($12::uuid IS NULL OR EXISTS(SELECT 1 FROM commerce_orders WHERE id=$12 AND ($6::uuid IS NULL OR user_id=$6)))
         ON CONFLICT DO NOTHING"
    ).bind(r.id).bind(&r.method).bind(r.delivery_method).bind(origin).bind(r.category_id)
        .bind(r.customer_id).bind(r.tier_id).bind(r.min_cents).bind(r.max_cents)
        .bind(r.includes_digital).bind(reason).bind(r.order_id).execute(&mut *tx).await?;
    if saved.rows_affected() != 1 {
        return Err(bad());
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details)
        SELECT $1,'commerce.payment_restriction.created',to_jsonb(r) FROM commerce_payment_restrictions r WHERE r.id=$2")
        .bind(actor).bind(r.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.configure").await?;
    sqlx::query(
        "WITH removed AS (DELETE FROM commerce_payment_restrictions WHERE id=$2 RETURNING *)
         INSERT INTO auth_audit_logs(user_id,event,details)
         SELECT $1,'commerce.payment_restriction.removed',to_jsonb(removed) FROM removed",
    )
    .bind(actor)
    .bind(id)
    .execute(&db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/payment-restrictions",
            get(list).post(save),
        )
        .route(
            "/api/admin/commerce/payment-restrictions/{id}",
            delete(remove),
        )
}

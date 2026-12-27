use super::*;
use axum::extract::Path;

#[derive(Deserialize)]
struct Dispatch {
    carrier: String,
    tracking_number: String,
    tracking_url: Option<String>,
}

async fn lock(tx: &mut Transaction<'_, Postgres>, order: Uuid) -> Result<()> {
    let status: String = sqlx::query_scalar(
        "SELECT status FROM commerce_orders WHERE id=$1 AND delivery_method='shipping' FOR UPDATE",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)?;
    if status != "paid" || orders::fulfillment_held(tx, order).await? {
        return Err(CONFLICT);
    }
    Ok(())
}

pub(in crate::auth) fn tracking_url(raw: Option<String>) -> Result<Option<String>> {
    raw.filter(|s| !s.trim().is_empty())
        .map(|value| {
            let value = addresses::clean(&value, 800, false)?;
            let url = reqwest::Url::parse(&value).map_err(|_| bad())?;
            if url.scheme() != "https"
                || url.domain().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(bad());
            }
            Ok(url.to_string())
        })
        .transpose()
}

async fn dispatch(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(request): Json<Dispatch>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "orders.manage").await?;
    let carrier = addresses::clean(&request.carrier, 100, false)?;
    let number = addresses::clean(&request.tracking_number, 140, false)?;
    let url = tracking_url(request.tracking_url)?;
    let mut tx = db.begin().await?;
    lock(&mut tx, order).await?;
    sqlx::query("INSERT INTO commerce_shipments(order_id,carrier,tracking_number,tracking_url,status)
        VALUES($1,$2,$3,$4,'dispatched') ON CONFLICT(order_id) DO UPDATE SET carrier=excluded.carrier,
        tracking_number=excluded.tracking_number,tracking_url=excluded.tracking_url WHERE commerce_shipments.status='dispatched'")
        .bind(order).bind(carrier).bind(number).bind(url).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details)
        VALUES($1,'commerce.shipment.dispatched',jsonb_build_object('order',$2::uuid))",
    )
    .bind(actor)
    .bind(order)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delivered(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "orders.manage").await?;
    let mut tx = db.begin().await?;
    if let Err(error) = lock(&mut tx, order).await {
        let done=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM commerce_shipments WHERE order_id=$1 AND status='delivered')")
            .bind(order).fetch_one(&mut *tx).await?;
        if done {
            return Ok(StatusCode::NO_CONTENT);
        }
        return Err(error);
    }
    let changed = sqlx::query(
        "UPDATE commerce_shipments SET status='delivered',delivered_at=now()
        WHERE order_id=$1 AND status='dispatched'",
    )
    .bind(order)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(CONFLICT);
    }
    orders::set_status(&mut tx, order, "fulfilled", Some(actor)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/orders/{id}/shipment", post(dispatch))
        .route("/api/admin/orders/{id}/shipment/delivered", post(delivered))
}

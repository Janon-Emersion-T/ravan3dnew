use super::*;

#[derive(Deserialize)]
struct Location {
    id: Uuid,
    name: String,
}

#[derive(Deserialize)]
struct Assignment {
    location_id: Uuid,
    variant_id: Option<Uuid>,
    expected_quantity: i32,
    quantity: i32,
    reason: String,
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "inventory.adjust").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'locations',(SELECT coalesce(jsonb_agg(to_jsonb(l) ORDER BY l.name,l.id),'[]') FROM finished_stock_locations l),
           'balances',(SELECT coalesce(jsonb_agg(to_jsonb(b)),'[]') FROM finished_stock_location_balances b WHERE b.product_id=$1),
           'reserved',(SELECT coalesce(jsonb_agg(to_jsonb(r)),'[]') FROM (
               SELECT l.variant_id,r.location_id,sum(r.quantity)::bigint AS quantity
               FROM finished_stock_location_reservations r JOIN commerce_order_lines l ON l.id=r.order_line_id
               JOIN commerce_orders o ON o.id=l.order_id
               WHERE l.product_id=$1 AND o.status='awaiting_payment' GROUP BY l.variant_id,r.location_id
            ) r))::text",
    ).bind(product).fetch_one(&db).await?;
    let data: serde_json::Value = serde_json::from_str(&raw).map_err(|_| bad())?;
    Ok(([("cache-control", "private, no-store")], Json(data)).into_response())
}

async fn add(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Location>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "inventory.adjust").await?;
    let name = addresses::clean(&input.name, 100, false)?;
    let count = sqlx::query(
        "WITH added AS (INSERT INTO finished_stock_locations VALUES($1,$2)
         ON CONFLICT DO NOTHING RETURNING *)
         INSERT INTO auth_audit_logs(user_id,event,details)
         SELECT $3,'catalog.stock.location.created',to_jsonb(added) FROM added",
    )
    .bind(input.id)
    .bind(&name)
    .bind(actor)
    .execute(&db)
    .await?
    .rows_affected();
    if count == 0
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM finished_stock_locations WHERE id=$1 AND name=$2)",
        )
        .bind(input.id)
        .bind(name)
        .fetch_one(&db)
        .await?
    {
        return Err(UNAVAILABLE);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn assign(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(input): Json<Assignment>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "inventory.adjust").await?;
    let reason = addresses::clean(&input.reason, 500, false)?;
    if input.quantity < 0 || input.expected_quantity < 0 {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let (stock, made_to_order): (i32, bool) =
        sqlx::query_as("SELECT stock,made_to_order FROM catalog_products WHERE id=$1 FOR UPDATE")
            .bind(product)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    let (stock, made_to_order) = if let Some(variant) = input.variant_id {
        sqlx::query_as(
            "SELECT stock,coalesce(made_to_order,$3) FROM catalog_product_variants WHERE product_id=$1 AND id=$2 FOR UPDATE",
        ).bind(product).bind(variant).bind(made_to_order).fetch_optional(&mut *tx).await?.ok_or(MISSING)?
    } else {
        (stock, made_to_order)
    };
    let (assigned, current): (i64,i32) = sqlx::query_as(
        "SELECT coalesce(sum(quantity),0),coalesce(max(quantity) FILTER (WHERE location_id=$3),0)
         FROM finished_stock_location_balances WHERE product_id=$1 AND variant_id IS NOT DISTINCT FROM $2",
    ).bind(product).bind(input.variant_id).bind(input.location_id).fetch_one(&mut *tx).await?;
    if made_to_order
        || current != input.expected_quantity
        || assigned - i64::from(current) + i64::from(input.quantity) > i64::from(stock)
    {
        return Err(UNAVAILABLE);
    }
    let count = sqlx::query(
        "INSERT INTO finished_stock_location_balances(location_id,product_id,variant_id,quantity)
         SELECT $1,$2,$3,$4 WHERE EXISTS(SELECT 1 FROM finished_stock_locations WHERE id=$1)
         ON CONFLICT(location_id,product_id,variant_id) DO UPDATE SET quantity=excluded.quantity",
    )
    .bind(input.location_id)
    .bind(product)
    .bind(input.variant_id)
    .bind(input.quantity)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if count == 0 {
        return Err(MISSING);
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'catalog.stock.location.assigned',
          jsonb_build_object('product',$2::uuid,'variant',$3::uuid,'location',$4::uuid,
              'before',$5::int,'after',$6::int,'reason',$7::text))",
    ).bind(actor).bind(product).bind(input.variant_id).bind(input.location_id).bind(current)
        .bind(input.quantity).bind(reason).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/catalog/stock-locations", post(add))
        .route(
            "/api/admin/catalog/products/{product}/stock-locations",
            get(list).post(assign),
        )
}

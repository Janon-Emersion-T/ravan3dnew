use super::*;
use axum::extract::Path;
mod locations;

const UNAVAILABLE: Error = Error(
    StatusCode::CONFLICT,
    "Check available stock and the eligible return quantity",
);
const MISSING: Error = Error(StatusCode::NOT_FOUND, "Finished stock record unavailable");

#[derive(Deserialize)]
struct Exception {
    id: Uuid,
    variant_id: Option<Uuid>,
    order_line_id: Option<Uuid>,
    kind: String,
    quantity: i32,
    reason: String,
}

async fn record(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(input): Json<Exception>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "inventory.adjust").await?;
    let reason = addresses::clean(&input.reason, 500, false)?;
    let is_return = matches!(input.kind.as_str(), "return_restock" | "return_damaged");
    if !matches!(
        input.kind.as_str(),
        "adjustment" | "damage" | "return_restock" | "return_damaged"
    ) || input.quantity == 0
        || is_return != input.order_line_id.is_some()
        || (is_return && input.quantity < 0)
        || (input.kind == "damage" && input.quantity > 0)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let sold = if let Some(line) = input.order_line_id {
        Some(sqlx::query_scalar::<_,i32>(
            "SELECT l.quantity FROM commerce_order_lines l JOIN commerce_orders o ON o.id=l.order_id
             WHERE l.id=$1 AND l.product_id=$2 AND l.variant_id IS NOT DISTINCT FROM $3
               AND l.stock_reserved AND o.status='fulfilled' FOR UPDATE OF o",
        ).bind(line).bind(product).bind(input.variant_id).fetch_optional(&mut *tx).await?.ok_or(MISSING)?)
    } else {
        None
    };
    let (stock, made_to_order): (i32, bool) =
        sqlx::query_as("SELECT stock,made_to_order FROM catalog_products WHERE id=$1 FOR UPDATE")
            .bind(product)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    let (before, made_to_order) = if let Some(variant) = input.variant_id {
        sqlx::query_as(
            "SELECT stock,coalesce(made_to_order,$3) FROM catalog_product_variants WHERE product_id=$1 AND id=$2 FOR UPDATE",
        ).bind(product).bind(variant).bind(made_to_order).fetch_optional(&mut *tx).await?.ok_or(MISSING)?
    } else {
        (stock, made_to_order)
    };
    let prior: Option<bool>=sqlx::query_scalar(
        "SELECT product_id=$2 AND variant_id IS NOT DISTINCT FROM $3 AND order_line_id IS NOT DISTINCT FROM $4
         AND actor=$5 AND kind=$6 AND quantity=$7 AND reason=$8 FROM finished_stock_exceptions WHERE id=$1",
    ).bind(input.id).bind(product).bind(input.variant_id).bind(input.order_line_id).bind(actor)
        .bind(&input.kind).bind(input.quantity).bind(&reason).fetch_optional(&mut *tx).await?;
    if let Some(same) = prior {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(UNAVAILABLE)
        };
    }
    if made_to_order {
        return Err(UNAVAILABLE);
    }
    if let Some(sold) = sold {
        let returned: i64=sqlx::query_scalar(
            "SELECT coalesce(sum(quantity),0)::bigint FROM finished_stock_exceptions WHERE order_line_id=$1",
        ).bind(input.order_line_id).fetch_one(&mut *tx).await?;
        if i64::from(input.quantity) > i64::from(sold) - returned {
            return Err(UNAVAILABLE);
        }
    }
    let adjustment = if input.kind == "return_damaged" {
        0
    } else {
        input.quantity
    };
    let assigned: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(quantity),0) FROM finished_stock_location_balances
         WHERE product_id=$1 AND variant_id IS NOT DISTINCT FROM $2",
    ).bind(product).bind(input.variant_id).fetch_one(&mut *tx).await?;
    let after = before
        .checked_add(adjustment)
        .filter(|n| i64::from(*n) >= assigned)
        .ok_or(UNAVAILABLE)?;
    let saved=sqlx::query(
        "INSERT INTO finished_stock_exceptions(id,product_id,variant_id,order_line_id,actor,kind,quantity,before_stock,after_stock,reason)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING",
    ).bind(input.id).bind(product).bind(input.variant_id).bind(input.order_line_id).bind(actor)
        .bind(input.kind).bind(input.quantity).bind(before).bind(after).bind(reason).execute(&mut *tx).await?;
    if saved.rows_affected() != 1 {
        return Err(UNAVAILABLE);
    }
    if let Some(variant) = input.variant_id {
        sqlx::query("UPDATE catalog_product_variants SET stock=$2,updated_at=now() WHERE id=$1")
            .bind(variant)
            .bind(after)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE catalog_products SET stock=$2,updated_at=now() WHERE id=$1")
            .bind(product)
            .bind(after)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn history(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "inventory.adjust").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(e ORDER BY e.recorded_at DESC,e.id),'[]')::text FROM (
         SELECT x.*,v.name AS variant FROM finished_stock_exceptions x
         LEFT JOIN catalog_product_variants v ON v.id=x.variant_id
         WHERE x.product_id=$1 ORDER BY x.recorded_at DESC,x.id LIMIT 100) e",
    )
    .bind(product)
    .fetch_one(&db)
    .await?;
    let data: serde_json::Value = serde_json::from_str(&raw).map_err(|_| bad())?;
    Ok(([("cache-control", "private, no-store")], Json(data)).into_response())
}

#[derive(Deserialize)]
struct Threshold {
    variant_id: Option<Uuid>,
    threshold: Option<i32>,
}

async fn report(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "inventory.adjust").await?;
    let raw: String = sqlx::query_scalar(
        "WITH items AS (
            SELECT id AS product_id,NULL::uuid AS variant_id,name,stock FROM catalog_products WHERE id=$1 AND NOT made_to_order
            UNION ALL
            SELECT v.product_id,v.id,v.name,v.stock FROM catalog_product_variants v
            JOIN catalog_products p ON p.id=v.product_id WHERE v.product_id=$1 AND NOT coalesce(v.made_to_order,p.made_to_order)
         ), quantities AS (
            SELECT l.variant_id,
                   coalesce(sum(l.quantity) FILTER (WHERE o.status='awaiting_payment'),0) AS reserved,
                   coalesce(sum(l.quantity) FILTER (WHERE o.status IN ('paid','fulfilled')),0) AS sold
            FROM commerce_order_lines l JOIN commerce_orders o ON o.id=l.order_id
            WHERE l.product_id=$1 AND l.stock_reserved GROUP BY l.variant_id
         ), movement AS (
            SELECT variant_id,
                   coalesce(sum(quantity) FILTER (WHERE kind IN ('return_restock','return_damaged')),0) AS returned,
                   coalesce(sum(CASE WHEN kind='damage' THEN -quantity::bigint WHEN kind='return_damaged' THEN quantity ELSE 0 END),0) AS damaged
            FROM finished_stock_exceptions WHERE product_id=$1 GROUP BY variant_id
         )
         SELECT coalesce(jsonb_agg(jsonb_build_object('variant_id',i.variant_id,'name',i.name,'available',i.stock,
            'reserved',coalesce(q.reserved,0),'sold',coalesce(q.sold,0),'returned',coalesce(m.returned,0),
            'damaged',coalesce(m.damaged,0),'threshold',t.threshold,'low_stock',coalesce(i.stock<=t.threshold,false))
            ORDER BY i.variant_id NULLS FIRST),'[]')::text
         FROM items i LEFT JOIN quantities q ON q.variant_id IS NOT DISTINCT FROM i.variant_id
         LEFT JOIN movement m ON m.variant_id IS NOT DISTINCT FROM i.variant_id
         LEFT JOIN finished_stock_thresholds t ON t.product_id=i.product_id AND t.variant_id IS NOT DISTINCT FROM i.variant_id",
    ).bind(product).fetch_one(&db).await?;
    let data: serde_json::Value = serde_json::from_str(&raw).map_err(|_| bad())?;
    Ok(([("cache-control", "private, no-store")], Json(data)).into_response())
}

async fn threshold(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(input): Json<Threshold>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "inventory.adjust").await?;
    if input.threshold.is_some_and(|threshold| threshold < 0) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let exists: bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM catalog_products p WHERE p.id=$1 AND
          (($2::uuid IS NULL AND NOT p.made_to_order) OR EXISTS (
            SELECT 1 FROM catalog_product_variants v WHERE v.product_id=p.id AND v.id=$2 AND NOT coalesce(v.made_to_order,p.made_to_order)
          )))",
    ).bind(product).bind(input.variant_id).fetch_one(&mut *tx).await?;
    if !exists {
        return Err(MISSING);
    }
    if let Some(value) = input.threshold {
        sqlx::query("INSERT INTO finished_stock_thresholds(product_id,variant_id,threshold,actor)
         VALUES($1,$2,$3,$4) ON CONFLICT(product_id,variant_id) DO UPDATE SET threshold=excluded.threshold,actor=excluded.actor,updated_at=now()")
            .bind(product).bind(input.variant_id).bind(value).bind(actor).execute(&mut *tx).await?;
    } else {
        sqlx::query("DELETE FROM finished_stock_thresholds WHERE product_id=$1 AND variant_id IS NOT DISTINCT FROM $2")
            .bind(product).bind(input.variant_id).execute(&mut *tx).await?;
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'catalog.stock.threshold',
         jsonb_build_object('product',$2::uuid,'variant',$3::uuid,'threshold',$4::integer))",
    )
    .bind(actor)
    .bind(product)
    .bind(input.variant_id)
    .bind(input.threshold)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .merge(locations::routes())
        .route(
            "/api/admin/catalog/products/{product}/stock-report",
            get(report).post(threshold),
        )
        .route(
            "/api/admin/catalog/products/{product}/stock-exceptions",
            get(history).post(record),
        )
}

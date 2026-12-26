use super::*;
use axum::extract::Path;
use serde_json::Value;

#[derive(Deserialize)]
struct Variant {
    name: String,
    sku: String,
    stock: i32,
    active: bool,
    price_cents: Option<i64>,
    made_to_order: Option<bool>,
    material: Option<String>,
    color: Option<String>,
    finish: Option<String>,
    strength: Option<String>,
    height_mm: Option<i32>,
    width_mm: Option<i32>,
    depth_mm: Option<i32>,
    weight_g: Option<i32>,
    image_url: Option<String>,
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Json<Value>> {
    staff::permission(&db, &h, "catalog.manage").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(json_agg(v ORDER BY lower(v.name), v.id), '[]')::text
         FROM catalog_product_variants v WHERE v.product_id = $1",
    )
    .bind(product)
    .fetch_one(&db)
    .await?;
    Ok(Json(serde_json::from_str(&raw).map_err(|_| bad())?))
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((product, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Variant>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    let name = input.name.trim();
    let sku = input.sku.trim();
    let material = input
        .material
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let color = input
        .color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let finish = input
        .finish
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let strength = input
        .strength
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let image = input
        .image_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if name.is_empty()
        || name.len() > 160
        || sku.is_empty()
        || sku.len() > 100
        || input.stock < 0
        || input
            .price_cents
            .is_some_and(|price| !(0..=100_000_000).contains(&price))
        || [material, color, finish, strength]
            .into_iter()
            .flatten()
            .any(|text| text.len() > 100)
        || [
            input.height_mm,
            input.width_mm,
            input.depth_mm,
            input.weight_g,
        ]
        .into_iter()
        .flatten()
        .any(|value| value <= 0)
        || image.is_some_and(|path| {
            path.len() > 500
                || !path.starts_with("/images/")
                || path.contains("..")
                || path.contains(['\\', '?', '#', '%'])
        })
    {
        return Err(bad());
    }

    let mut tx = db.begin().await?;
    // Serialize writes for the same parent, including additions near the variant limit.
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM catalog_products WHERE id = $1 FOR UPDATE")
            .bind(product)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(Error(StatusCode::NOT_FOUND, "Product unavailable"));
    }

    let has_capacity: bool = sqlx::query_scalar(
        "SELECT count(*) < 250 OR coalesce(bool_or(id = $2), false)
         FROM catalog_product_variants WHERE product_id = $1",
    )
    .bind(product)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if !has_capacity {
        return Err(Error(
            StatusCode::CONFLICT,
            "This product has reached its variant limit",
        ));
    }

    let saved = sqlx::query(
        "INSERT INTO catalog_product_variants (
            id, product_id, name, sku, active, price_cents, stock, made_to_order, material,
            color, finish, strength, height_mm, width_mm, depth_mm, weight_g, image_url
         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
         ON CONFLICT (id) DO UPDATE SET
            name = EXCLUDED.name, sku = EXCLUDED.sku, active = EXCLUDED.active,
            price_cents = EXCLUDED.price_cents, stock = EXCLUDED.stock,
            made_to_order = EXCLUDED.made_to_order, material = EXCLUDED.material,
            color = EXCLUDED.color, finish = EXCLUDED.finish, strength = EXCLUDED.strength,
            height_mm = EXCLUDED.height_mm, width_mm = EXCLUDED.width_mm,
            depth_mm = EXCLUDED.depth_mm, weight_g = EXCLUDED.weight_g,
            image_url = EXCLUDED.image_url, updated_at = now()
         WHERE catalog_product_variants.product_id = EXCLUDED.product_id",
    )
    .bind(id)
    .bind(product)
    .bind(name)
    .bind(sku)
    .bind(input.active)
    .bind(input.price_cents)
    .bind(input.stock)
    .bind(input.made_to_order)
    .bind(material)
    .bind(color)
    .bind(finish)
    .bind(strength)
    .bind(input.height_mm)
    .bind(input.width_mm)
    .bind(input.depth_mm)
    .bind(input.weight_g)
    .bind(image)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if error
            .as_database_error()
            .is_some_and(|db| db.is_unique_violation())
        {
            Error(
                StatusCode::CONFLICT,
                "This variant name or SKU is already in use",
            )
        } else {
            error.into()
        }
    })?;
    if saved.rows_affected() != 1 {
        return Err(Error(
            StatusCode::NOT_FOUND,
            "Variant unavailable for this product",
        ));
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id, event, details)
         VALUES ($1, 'catalog.variant.save', jsonb_build_object('product', $2::uuid, 'variant', $3::uuid))",
    )
    .bind(actor)
    .bind(product)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/catalog/products/{product}/variants", get(list))
        .route(
            "/api/admin/catalog/products/{product}/variants/{id}",
            post(save),
        )
}

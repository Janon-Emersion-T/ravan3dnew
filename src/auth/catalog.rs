use super::*;
use axum::extract::Path;
use serde_json::Value;
async fn rows(db: &PgPool, query: &'static str) -> Result<Json<Value>> {
    let raw: String = sqlx::query_scalar(query).fetch_one(db).await?;
    Ok(Json(serde_json::from_str(&raw).map_err(|_| bad())?))
}
async fn categories(State(db): State<PgPool>, h: HeaderMap) -> Result<Json<Value>> {
    staff::permission(&db, &h, "catalog.manage").await?;
    rows(
        &db,
        "SELECT coalesce(json_agg(c ORDER BY name),'[]')::text FROM catalog_categories c",
    )
    .await
}
#[derive(Deserialize)]
struct Category {
    name: String,
    active: bool,
}
async fn category_save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(v): Json<Category>,
) -> Result<StatusCode> {
    origin(&h)?;
    staff::permission(&db, &h, "catalog.manage").await?;
    if v.name.trim().is_empty() || v.name.len() > 120 {
        return Err(bad());
    }
    sqlx::query("INSERT INTO catalog_categories(id,name,active) VALUES($1,$2,$3) ON CONFLICT(id) DO UPDATE SET name=excluded.name,active=excluded.active").bind(id).bind(v.name.trim()).bind(v.active).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn admin_products(State(db): State<PgPool>, h: HeaderMap) -> Result<Json<Value>> {
    staff::permission(&db, &h, "catalog.manage").await?;
    rows(
        &db,
        "SELECT coalesce(json_agg(p ORDER BY name),'[]')::text FROM catalog_products p",
    )
    .await
}
async fn public_products(State(db): State<PgPool>) -> Result<Json<Value>> {
    rows(&db,"SELECT coalesce(json_agg(p ORDER BY name),'[]')::text FROM (SELECT p.*,c.name AS category FROM catalog_products p JOIN catalog_categories c ON c.id=p.category_id WHERE p.published AND c.active) p").await
}
#[derive(Deserialize)]
struct Product {
    category_id: Uuid,
    name: String,
    slug: String,
    description: String,
    sku: String,
    price_cents: i64,
    sale_cents: Option<i64>,
    stock: i32,
    made_to_order: bool,
    published: bool,
    material: String,
    color: String,
    height_mm: i32,
    width_mm: i32,
    depth_mm: i32,
    weight_g: i32,
    image_url: String,
}
async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(v): Json<Product>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    if v.name.trim().is_empty()
        || v.name.len() > 200
        || v.slug.is_empty()
        || v.slug.len() > 160
        || !v
            .slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || v.sku.trim().is_empty()
        || v.sku.len() > 100
        || v.description.len() > 20000
        || v.material.len() > 100
        || v.color.len() > 100
        || v.price_cents < 0
        || v.price_cents > 100000000
        || v.sale_cents.is_some_and(|s| s < 0 || s >= v.price_cents)
        || v.stock < 0
        || [v.height_mm, v.width_mm, v.depth_mm, v.weight_g]
            .iter()
            .any(|n| *n <= 0)
        || v.image_url.len() > 500
        || (!v.image_url.is_empty()
            && (!v.image_url.starts_with("/images/")
                || v.image_url.contains("..")
                || v.image_url.contains(['\\', '?', '#', '%'])))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO catalog_products(id,category_id,name,slug,description,sku,price_cents,sale_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g,image_url) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18) ON CONFLICT(id) DO UPDATE SET category_id=excluded.category_id,name=excluded.name,slug=excluded.slug,description=excluded.description,sku=excluded.sku,price_cents=excluded.price_cents,sale_cents=excluded.sale_cents,stock=excluded.stock,made_to_order=excluded.made_to_order,published=excluded.published,material=excluded.material,color=excluded.color,height_mm=excluded.height_mm,width_mm=excluded.width_mm,depth_mm=excluded.depth_mm,weight_g=excluded.weight_g,image_url=excluded.image_url,updated_at=now()")
 .bind(id).bind(v.category_id).bind(v.name.trim()).bind(v.slug).bind(v.description).bind(v.sku.trim()).bind(v.price_cents).bind(v.sale_cents).bind(v.stock).bind(v.made_to_order).bind(v.published).bind(v.material).bind(v.color).bind(v.height_mm).bind(v.width_mm).bind(v.depth_mm).bind(v.weight_g).bind(v.image_url).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'catalog.product.save',jsonb_build_object('product',$2::text))").bind(actor).bind(id.to_string()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/catalog/products", get(public_products))
        .route("/api/admin/catalog/categories", get(categories))
        .route("/api/admin/catalog/categories/{id}", post(category_save))
        .route("/api/admin/catalog/products", get(admin_products))
        .route("/api/admin/catalog/products/{id}", post(save))
}

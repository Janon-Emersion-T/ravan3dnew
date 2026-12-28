use super::*;
use axum::extract::{Path, Query};
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

pub(super) mod collection;

#[derive(Deserialize, FromRow, Serialize)]
struct Rules {
    #[serde(default)]
    studio_enabled: bool,
    enabled: bool,
    independent_scaling: bool,
    min_scale_percent: i32,
    max_scale_percent: i32,
    base_print_minutes: i32,
    surcharge_cents: i64,
    max_quantity: i32,
}

#[derive(Deserialize)]
struct Request {
    variant_id: Option<Uuid>,
    scale_percent: i32,
    dimensions_mm: Option<[i32; 3]>,
    quantity: i32,
    target_weight_g: Option<i32>,
    instructions: Option<String>,
}

#[derive(FromRow)]
struct Base {
    revision: i64,
    independent_scaling: bool,
    min_scale_percent: i32,
    max_scale_percent: i32,
    base_print_minutes: i32,
    surcharge_cents: i64,
    max_quantity: i32,
    sku: String,
    name: String,
    material: String,
    color: String,
    finish: Option<String>,
    height_mm: i32,
    width_mm: i32,
    depth_mm: i32,
    weight_g: i32,
    unit_cents: i64,
}

#[derive(Serialize)]
struct Estimate {
    rules_revision: i64,
    product: String,
    sku: String,
    variant_id: Option<Uuid>,
    material: String,
    color: String,
    finish: Option<String>,
    original_dimensions_mm: [i32; 3],
    dimensions_mm: [i32; 3],
    estimated_weight_g: i64,
    estimated_print_minutes: i64,
    quantity: i32,
    estimated_subtotal_cents: i64,
    estimate_source: manufacturing_estimate::Source,
    target_weight_g: Option<i32>,
    instructions: String,
}

fn estimate(base: Base, input: Request) -> Result<Estimate> {
    let instructions = input.instructions.unwrap_or_default().trim().to_owned();
    if !(1..=base.max_quantity).contains(&input.quantity)
        || !(base.min_scale_percent..=base.max_scale_percent).contains(&input.scale_percent)
        || input
            .target_weight_g
            .is_some_and(|weight| !(1..=1_000_000).contains(&weight))
        || instructions.len() > 2_000
        || (input.dimensions_mm.is_some()
            && (!base.independent_scaling || input.scale_percent != 100))
    {
        return Err(bad());
    }
    let original = [base.height_mm, base.width_mm, base.depth_mm];
    if original.iter().any(|&size| !(1..=100_000).contains(&size)) {
        return Err(Error(
            StatusCode::CONFLICT,
            "The product needs staff configuration before it can be customized",
        ));
    }
    let scaled = |size| {
        (i64::from(size) * i64::from(input.scale_percent) + 50)
            .div_euclid(100)
            .max(1) as i32
    };
    let dimensions = input.dimensions_mm.unwrap_or_else(|| original.map(scaled));
    if let Some(custom) = input.dimensions_mm {
        for (reference, chosen) in original.into_iter().zip(custom) {
            let relative = i64::from(chosen) * 100;
            if chosen <= 0
                || relative < i64::from(reference) * i64::from(base.min_scale_percent)
                || relative > i64::from(reference) * i64::from(base.max_scale_percent)
            {
                return Err(Error(
                    StatusCode::BAD_REQUEST,
                    "A dimension is outside the configured range",
                ));
            }
        }
    }
    let estimate = manufacturing_estimate::catalog_reference(
        original,
        dimensions,
        base.weight_g,
        base.base_print_minutes,
        base.unit_cents,
        base.surcharge_cents,
        input.quantity,
    )?;
    Ok(Estimate {
        rules_revision: base.revision,
        product: base.name,
        sku: base.sku,
        variant_id: input.variant_id,
        material: base.material,
        color: base.color,
        finish: base.finish,
        original_dimensions_mm: original,
        dimensions_mm: dimensions,
        estimated_weight_g: estimate.weight_g,
        estimated_print_minutes: estimate.print_minutes,
        quantity: input.quantity,
        estimated_subtotal_cents: estimate.subtotal_cents,
        estimate_source: manufacturing_estimate::Source::CatalogReference,
        target_weight_g: input.target_weight_g,
        instructions,
    })
}

async fn calculate(db: &PgPool, product: Uuid, input: Request) -> Result<Estimate> {
    let base = sqlx::query_as(
        "SELECT r.revision, r.independent_scaling, r.min_scale_percent, r.max_scale_percent,
                r.base_print_minutes, r.surcharge_cents, r.max_quantity, o.sku, o.name,
                o.material, o.color, o.finish, o.height_mm, o.width_mm, o.depth_mm, o.weight_g, o.unit_cents
         FROM catalog_customization_rules r JOIN catalog_sellable_offers o ON o.product_id = r.product_id
         WHERE r.product_id = $1 AND o.variant_id IS NOT DISTINCT FROM $2 AND r.enabled",
    )
    .bind(product)
    .bind(input.variant_id)
    .fetch_optional(db)
    .await?
    .ok_or(Error(StatusCode::NOT_FOUND, "Customization is unavailable for this product option"))?;
    estimate(base, input)
}

async fn public_rules(State(db): State<PgPool>, Path(product): Path<Uuid>) -> Result<Json<Value>> {
    let result: Option<(bool, i32, i32, i32)> = sqlx::query_as(
        "SELECT r.independent_scaling, r.min_scale_percent, r.max_scale_percent, r.max_quantity
         FROM catalog_customization_rules r JOIN catalog_products p ON p.id = r.product_id
         JOIN catalog_categories c ON c.id = p.category_id
         WHERE r.product_id = $1 AND r.enabled AND p.published AND c.active",
    )
    .bind(product)
    .fetch_optional(&db)
    .await?;
    let (independent, min, max, quantity) =
        result.ok_or(Error(StatusCode::NOT_FOUND, "Customization is unavailable"))?;
    Ok(Json(
        json!({"independent_scaling": independent, "min_scale_percent": min,
                   "max_scale_percent": max, "max_quantity": quantity}),
    ))
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(input): Json<Request>,
) -> Result<Json<Estimate>> {
    origin(&h)?;
    Ok(Json(calculate(&db, product, input).await?))
}

async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((product, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Request>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (user, _, _) = customer(&db, &h).await?;
    let result = calculate(&db, product, input).await?;
    let snapshot = serde_json::to_string(&result).map_err(|_| bad())?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let created = sqlx::query(
        "INSERT INTO catalog_customization_requests(id, user_id, product_id, variant_id, rules_revision, snapshot)
         SELECT $1, $2, $3, $4, $5, $6::jsonb
         WHERE (SELECT count(*) FROM catalog_customization_requests
                WHERE user_id = $2 AND created_at >= now() - interval '1 day') < 20
         ON CONFLICT(user_id, id) DO NOTHING",
    )
    .bind(id).bind(user).bind(product).bind(result.variant_id)
    .bind(result.rules_revision).bind(snapshot).execute(&mut *tx).await?;
    if created.rows_affected() == 0 {
        let same_product: Option<Uuid> = sqlx::query_scalar(
            "SELECT product_id FROM catalog_customization_requests WHERE user_id = $1 AND id = $2",
        )
        .bind(user)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if same_product != Some(product) {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                "Daily customization request limit reached",
            ));
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Page {
    page: Option<i64>,
}

async fn list(db: &PgPool, user: Option<Uuid>, page: i64) -> Result<Response> {
    if !(1..=10_000).contains(&page) {
        return Err(bad());
    }
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(json_agg(r ORDER BY r.status DESC, r.created_at DESC, r.id), '[]')::text
         FROM (
            SELECT r.id,r.user_id,r.status,r.snapshot,r.quoted_cents,r.review_note,r.created_at,r.quote_expires_at,
                (SELECT p.order_id FROM commerce_quote_purchases p WHERE p.user_id=r.user_id AND p.catalog_request_id=r.id) AS order_id
            FROM catalog_customization_requests r WHERE ($1::uuid IS NULL OR r.user_id=$1)
            ORDER BY r.status DESC,r.created_at DESC,r.id LIMIT 26 OFFSET $2
         ) r",
    )
    .bind(user)
    .bind((page - 1) * 25)
    .fetch_one(db)
    .await?;
    let mut items: Vec<Value> = serde_json::from_str(&raw).map_err(|_| bad())?;
    let has_more = items.len() > 25 && page < 10_000;
    items.truncate(25);
    Ok((
        [("cache-control", "no-store")],
        Json(json!({"items": items, "has_more": has_more})),
    )
        .into_response())
}

async fn customer_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    list(&db, Some(user), page.page.unwrap_or(1)).await
}

async fn staff_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Response> {
    staff::permission(&db, &h, "customization.review").await?;
    list(&db, None, page.page.unwrap_or(1)).await
}

#[derive(Deserialize)]
struct Review {
    quoted_cents: Option<i64>,
    validity_days: Option<i32>,
    note: String,
}

async fn review(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((user, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Review>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "customization.review").await?;
    let note = input.note.trim();
    let days = input.validity_days.unwrap_or(14);
    if !(1..=90).contains(&days) {
        return Err(bad());
    }
    if note.is_empty()
        || note.len() > 2_000
        || input
            .quoted_cents
            .is_some_and(|price| !(0..=100_000_000).contains(&price))
    {
        return Err(bad());
    }
    let status = if input.quoted_cents.is_some() {
        "quoted"
    } else {
        "declined"
    };
    let mut tx = db.begin().await?;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM catalog_customization_requests WHERE user_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error(
        StatusCode::NOT_FOUND,
        "Customization request unavailable",
    ))?;
    let floor:i64=sqlx::query_scalar("SELECT coalesce(p.floor_cents,0)*(r.snapshot->>'quantity')::bigint
        FROM catalog_customization_requests r LEFT JOIN catalog_live_prices p ON p.product_id=r.product_id AND p.variant_id IS NOT DISTINCT FROM r.variant_id
        WHERE r.id=$1").bind(id).fetch_one(&mut *tx).await?;
    if input.quoted_cents.is_some_and(|v| v < floor) {
        return Err(Error(
            StatusCode::CONFLICT,
            "The quotation is below the configured minimum price",
        ));
    }
    let changed = sqlx::query(
        "UPDATE catalog_customization_requests r SET quote_floor_cents=$8,status=$3,quoted_cents=$4,review_note=$5,
                reviewed_by=$6,reviewed_at=now(),
                quote_expires_at=CASE WHEN $3='quoted' THEN now()+make_interval(days=>$7) END
         WHERE user_id=$1 AND id=$2 AND (status='requested' OR (status='quoted'
            AND (quote_expires_at IS NULL OR quote_expires_at<=now())
            AND NOT EXISTS(SELECT 1 FROM commerce_quote_purchases p WHERE p.user_id=r.user_id AND p.catalog_request_id=r.id)))",
    )
    .bind(user).bind(id).bind(status).bind(input.quoted_cents).bind(note).bind(actor).bind(days).bind(floor)
    .execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "This request is no longer pending",
        ));
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id, event, details) VALUES
            ($1,'catalog.customization.review',jsonb_build_object('request',$2::uuid,'status',$3::text))",
    )
    .bind(actor).bind(id).bind(status).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn read_rules(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Json<Option<Rules>>> {
    staff::permission(&db, &h, "catalog.manage").await?;
    let record = sqlx::query_as(
        "SELECT enabled, studio_enabled, independent_scaling, min_scale_percent, max_scale_percent,
                base_print_minutes, surcharge_cents, max_quantity
         FROM catalog_customization_rules WHERE product_id = $1",
    )
    .bind(product)
    .fetch_optional(&db)
    .await?;
    Ok(Json(record))
}

async fn save_rules(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(r): Json<Rules>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    if !(10..=100).contains(&r.min_scale_percent)
        || !(100..=300).contains(&r.max_scale_percent)
        || !(1..=10_080).contains(&r.base_print_minutes)
        || !(0..=10_000_000).contains(&r.surcharge_cents)
        || !(1..=99).contains(&r.max_quantity)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let changed = sqlx::query(
        "INSERT INTO catalog_customization_rules(product_id,enabled,independent_scaling,min_scale_percent,
                                                 max_scale_percent,base_print_minutes,surcharge_cents,max_quantity,studio_enabled)
         SELECT id,$2,$3,$4,$5,$6,$7,$8,$9 FROM catalog_products WHERE id = $1
         ON CONFLICT(product_id) DO UPDATE SET revision = catalog_customization_rules.revision + 1,
            enabled = EXCLUDED.enabled, independent_scaling = EXCLUDED.independent_scaling,
            min_scale_percent = EXCLUDED.min_scale_percent, max_scale_percent = EXCLUDED.max_scale_percent,
            base_print_minutes = EXCLUDED.base_print_minutes, surcharge_cents = EXCLUDED.surcharge_cents,
            max_quantity = EXCLUDED.max_quantity, studio_enabled = EXCLUDED.studio_enabled",
    )
    .bind(product).bind(r.enabled).bind(r.independent_scaling).bind(r.min_scale_percent)
    .bind(r.max_scale_percent).bind(r.base_print_minutes).bind(r.surcharge_cents).bind(r.max_quantity)
    .bind(r.studio_enabled)
    .execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(Error(StatusCode::NOT_FOUND, "Product unavailable"));
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details)
         VALUES($1,'catalog.customization.configure',jsonb_build_object('product',$2::uuid))",
    )
    .bind(actor)
    .bind(product)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .merge(collection::routes())
        .route(
            "/api/catalog/customization/{product}",
            get(public_rules).post(preview),
        )
        .route(
            "/api/catalog/customization/{product}/requests/{id}",
            post(submit),
        )
        .route("/api/customization/requests", get(customer_list))
        .route("/api/admin/customization/requests", get(staff_list))
        .route(
            "/api/admin/customization/requests/{user}/{id}",
            post(review),
        )
        .route(
            "/api/admin/catalog/customization/{product}",
            get(read_rules).post(save_rules),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires an isolated PostgreSQL instance in DATABASE_URL"]
    async fn deterministic_customization_is_product_scoped(pool: PgPool) {
        let category = Uuid::new_v4();
        let product = Uuid::new_v4();
        let variant = Uuid::new_v4();
        sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Stands')")
            .bind(category)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO catalog_products (
                id, category_id, name, slug, description, sku, price_cents, stock,
                made_to_order, published, material, color, height_mm, width_mm, depth_mm, weight_g
             ) VALUES ($1,$2,'Stand','stand','','STAND',2000,0,true,true,'PLA','Blue',120,50,80,100)",
        ).bind(product).bind(category).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO catalog_product_variants (id,product_id,name,sku,stock,color)
             VALUES($1,$2,'White','STAND-W',0,'White')",
        )
        .bind(variant)
        .bind(product)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO catalog_customization_rules (
                product_id,enabled,independent_scaling,min_scale_percent,max_scale_percent,
                base_print_minutes,surcharge_cents,max_quantity
             ) VALUES($1,true,true,75,150,60,500,10)",
        )
        .bind(product)
        .execute(&pool)
        .await
        .unwrap();

        let input = |dimensions| Request {
            variant_id: Some(variant),
            scale_percent: 100,
            dimensions_mm: Some(dimensions),
            quantity: 2,
            target_weight_g: Some(140),
            instructions: Some("Personalized label".into()),
        };
        let result = calculate(&pool, product, input([180, 50, 80]))
            .await
            .unwrap();
        assert_eq!(result.estimated_weight_g, 150);
        assert!(matches!(
            result.estimate_source,
            manufacturing_estimate::Source::CatalogReference
        ));
        assert_eq!(result.target_weight_g, Some(140));
        assert_eq!(result.estimated_print_minutes, 90);
        assert_eq!(result.estimated_subtotal_cents, 7000);
        assert_eq!(result.color, "White");
        assert_eq!(result.original_dimensions_mm, [120, 50, 80]);
        assert_eq!(
            calculate(&pool, product, input([181, 50, 80]))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::BAD_REQUEST
        );
        sqlx::query("UPDATE catalog_customization_rules SET enabled=false WHERE product_id=$1")
            .bind(product)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            calculate(&pool, product, input([180, 50, 80]))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        let unchanged: (i32, i32) =
            sqlx::query_as("SELECT height_mm,weight_g FROM catalog_products WHERE id=$1")
                .bind(product)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(unchanged, (120, 100));
    }
}

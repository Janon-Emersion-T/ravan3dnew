use super::*;
use axum::extract::{Path, Query};
use serde_json::Value;

const PAGE_SIZE: i64 = 24;

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[default]
    Name,
    PriceLow,
    PriceHigh,
    Newest,
}

impl Sort {
    fn key(&self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::PriceLow => "price_low",
            Self::PriceHigh => "price_high",
            Self::Newest => "newest",
        }
    }
}

#[derive(Deserialize)]
struct Browse {
    #[serde(default)]
    q: String,
    category: Option<Uuid>,
    #[serde(default)]
    sort: Sort,
    page: Option<i64>,
}

fn parse_json(raw: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|error| {
        eprintln!("Invalid catalog query result: {error}");
        Error(StatusCode::INTERNAL_SERVER_ERROR, "Catalog unavailable")
    })
}

async fn browse(State(db): State<PgPool>, Query(input): Query<Browse>) -> Result<Json<Value>> {
    let page = input.page.unwrap_or(1);
    let query = input.q.trim();
    if !(1..=10_000).contains(&page) || query.chars().count() > 120 || query.contains('\0') {
        return Err(bad());
    }

    let statement =
        "SELECT row_to_json(item)::text FROM (
            SELECT p.id, p.slug, p.name, p.description, price.price_cents, price.sale_cents,
                   p.image_url, p.made_to_order, p.stock > 0 AS in_stock,
                   c.name AS category, coalesce(price.sale_cents, price.price_cents) AS actual_price,
                   p.updated_at, EXISTS (SELECT 1 FROM catalog_resolved_variants v
                       WHERE v.product_id = p.id AND v.active AND (v.stock > 0 OR v.made_to_order))
                       AS variant_available
            FROM catalog_products p JOIN catalog_categories c ON c.id = p.category_id
            JOIN catalog_live_base price ON price.product_id=p.id
            WHERE p.published AND c.active AND ($1::uuid IS NULL OR c.id = $1)
              AND ($2 = '' OR strpos(lower(concat_ws(' ', p.name, p.description, p.sku, c.name)), lower($2)) > 0
                  OR EXISTS (SELECT 1 FROM catalog_product_variants v
                             WHERE v.product_id = p.id AND v.active
                               AND strpos(lower(concat_ws(' ', v.name, v.sku)), lower($2)) > 0))
        ) item ORDER BY
            CASE WHEN $3 = 'price_low' THEN actual_price END ASC,
            CASE WHEN $3 = 'price_high' THEN actual_price END DESC,
            CASE WHEN $3 = 'newest' THEN updated_at END DESC,
            lower(name), id LIMIT $4 OFFSET $5";
    let mut items = sqlx::query_scalar::<_, String>(statement)
        .bind(input.category)
        .bind(query)
        .bind(input.sort.key())
        .bind(PAGE_SIZE + 1)
        .bind((page - 1) * PAGE_SIZE)
        .fetch_all(&db)
        .await?;
    let has_more = items.len() as i64 > PAGE_SIZE;
    items.truncate(PAGE_SIZE as usize);
    let items = items
        .iter()
        .map(|raw| parse_json(raw))
        .collect::<Result<Vec<_>>>()?;
    let categories: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT c.id, c.name FROM catalog_categories c
         WHERE c.active AND EXISTS (
             SELECT 1 FROM catalog_products p WHERE p.category_id = c.id AND p.published
         )
         ORDER BY lower(c.name), c.id",
    )
    .fetch_all(&db)
    .await?;
    Ok(Json(json!({
        "items": items,
        "page": page,
        "has_more": has_more && page < 10_000,
        "categories": categories.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>()
    })))
}

async fn detail(State(db): State<PgPool>, Path(slug): Path<String>) -> Result<Json<Value>> {
    let row: Option<String> = sqlx::query_scalar(
        "SELECT row_to_json(item)::text FROM (
            SELECT p.id, p.slug, p.name, p.description, p.sku, price.price_cents, price.sale_cents,
                   p.image_url, p.made_to_order, p.stock > 0 AS in_stock,
                   p.height_mm, p.width_mm, p.depth_mm, p.weight_g, p.material, p.color,
                   c.name AS category, EXISTS (
                       SELECT 1 FROM catalog_preview_models m WHERE m.product_id = p.id
                   ) AS has_preview, EXISTS (
                       SELECT 1 FROM catalog_customization_rules r CROSS JOIN studio_settings s
                       WHERE r.product_id=p.id AND r.studio_enabled AND s.enabled AND s.catalog
                   ) AS studio_enabled, (
                       SELECT coalesce(json_agg(item ORDER BY lower(item.name), item.id), '[]')
                       FROM (
                           SELECT v.id, v.name, v.sku, vp.price_cents, vp.sale_cents, v.image_url,
                                  v.made_to_order, v.stock > 0 AS in_stock, v.material, v.color,
                                  v.finish, v.strength, v.height_mm, v.width_mm, v.depth_mm, v.weight_g
                           FROM catalog_resolved_variants v JOIN catalog_live_prices vp ON vp.variant_id=v.id
                           WHERE v.product_id = p.id AND v.active
                       ) item
                   ) AS variants
            FROM catalog_products p JOIN catalog_categories c ON c.id = p.category_id
            JOIN catalog_live_base price ON price.product_id=p.id
            WHERE p.slug = $1 AND p.published AND c.active
        ) item",
    )
    .bind(slug)
    .fetch_optional(&db)
    .await?;
    let row = row.ok_or(Error(StatusCode::NOT_FOUND, "Product unavailable"))?;
    Ok(Json(parse_json(&row)?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/catalog/browse", get(browse))
        .route("/api/catalog/products/{slug}", get(detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires an isolated PostgreSQL instance in DATABASE_URL"]
    async fn catalog_browse_and_detail(pool: PgPool) {
        let public_category = Uuid::new_v4();
        let inactive_category = Uuid::new_v4();
        for (id, name, active) in [
            (public_category, "Desk accessories", true),
            (inactive_category, "Inactive", false),
        ] {
            sqlx::query("INSERT INTO catalog_categories (id, name, active) VALUES ($1, $2, $3)")
                .bind(id)
                .bind(name)
                .bind(active)
                .execute(&pool)
                .await
                .unwrap();
        }

        for index in 0..27 {
            let slug = format!("desk-stand-{index:02}");
            let category = if index == 26 {
                inactive_category
            } else {
                public_category
            };
            sqlx::query(
                "INSERT INTO catalog_products (
                    id, category_id, name, slug, description, sku, price_cents, sale_cents,
                    stock, made_to_order, published, material, color, height_mm, width_mm, depth_mm, weight_g
                 ) VALUES (
                    $1, $2, $3, $3, 'Phone stand', $3, 2000 + $4, $5,
                    0, $4 = 0, $4 <> 25, 'PLA', 'Blue', 120, 55, 80, 105
                 )",
            )
            .bind(Uuid::new_v4())
            .bind(category)
            .bind(slug)
            .bind(index)
            .bind((index == 24).then_some(1500_i64))
            .execute(&pool)
            .await
            .unwrap();
        }

        let product: Uuid =
            sqlx::query_scalar("SELECT id FROM catalog_products WHERE slug = 'desk-stand-24'")
                .fetch_one(&pool)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO catalog_product_variants
                 (id, product_id, name, sku, active, stock, height_mm, price_cents)
             VALUES ($1, $3, 'Tall', 'TALL-OPTION', true, 3, 180, NULL),
                    ($2, $3, 'Hidden', 'SECRET-OPTION', false, 3, NULL, 3000)",
        )
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(product)
        .execute(&pool)
        .await
        .unwrap();

        let request = |page, q: &str, sort| Browse {
            q: q.to_owned(),
            category: Some(public_category),
            sort,
            page: Some(page),
        };
        let Json(first) = browse(
            State(pool.clone()),
            Query(request(1, "PHONE", Sort::PriceLow)),
        )
        .await
        .unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 24);
        assert_eq!(first["items"][0]["slug"], "desk-stand-24");
        assert_eq!(first["has_more"], true);
        assert_eq!(first["categories"].as_array().unwrap().len(), 1);

        let Json(second) = browse(
            State(pool.clone()),
            Query(request(2, "PHONE", Sort::PriceLow)),
        )
        .await
        .unwrap();
        assert_eq!(second["items"].as_array().unwrap().len(), 1);
        assert_eq!(second["items"][0]["slug"], "desk-stand-23");
        assert_eq!(second["has_more"], false);

        let Json(no_match) = browse(State(pool.clone()), Query(request(1, "%", Sort::Name)))
            .await
            .unwrap();
        assert_eq!(no_match["items"], json!([]));

        let Json(visible) = detail(State(pool.clone()), Path("desk-stand-00".into()))
            .await
            .unwrap();
        assert_eq!(visible["made_to_order"], true);
        assert_eq!(visible["weight_g"], 105);
        let Json(matching) = browse(
            State(pool.clone()),
            Query(request(1, "TALL-OPTION", Sort::Name)),
        )
        .await
        .unwrap();
        assert_eq!(matching["items"].as_array().unwrap().len(), 1);
        assert_eq!(matching["items"][0]["variant_available"], true);
        let Json(hidden_match) = browse(
            State(pool.clone()),
            Query(request(1, "SECRET-OPTION", Sort::Name)),
        )
        .await
        .unwrap();
        assert_eq!(hidden_match["items"], json!([]));
        let Json(with_variant) = detail(State(pool.clone()), Path("desk-stand-24".into()))
            .await
            .unwrap();
        let variants = with_variant["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0]["height_mm"], 180);
        assert_eq!(variants[0]["width_mm"], 55);
        assert_eq!(variants[0]["sale_cents"], 1500);
        assert_eq!(variants[0]["in_stock"], true);

        for hidden in ["desk-stand-25", "desk-stand-26", "missing"] {
            assert_eq!(
                detail(State(pool.clone()), Path(hidden.into()))
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::NOT_FOUND
            );
        }
    }
}

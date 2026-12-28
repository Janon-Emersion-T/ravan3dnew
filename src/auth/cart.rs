use super::*;
use axum::{extract::Path, routing::put};
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction};

const MAX_QUANTITY: i32 = 99;
const MAX_LINES: i64 = 50;

#[derive(Deserialize)]
struct Item {
    variant_id: Option<Uuid>,
    quantity: i32,
}

#[derive(Deserialize)]
struct SaveOffer {
    saved: bool,
}

#[derive(FromRow, Serialize)]
struct CartLine {
    id: Uuid,
    product_id: Uuid,
    variant_id: Option<Uuid>,
    name: String,
    variant_name: Option<String>,
    slug: Option<String>,
    quantity: i32,
    unit_cents: Option<i64>,
    original_unit_cents: Option<i64>,
    available: bool,
}

async fn lines(db: &PgPool, user: Uuid) -> Result<Vec<CartLine>> {
    Ok(sqlx::query_as(
        "SELECT l.id, l.product_id, l.variant_id, p.name, v.name AS variant_name,
                o.slug,l.quantity,CASE WHEN o.unit_cents IS NOT NULL THEN greatest(o.floor_cents,membership_unit_cents(o.unit_cents,
                    CASE WHEN o.membership_discount THEN coalesce(m.discount_basis_points,0) ELSE 0 END)) END AS unit_cents,
                o.unit_cents AS original_unit_cents,
                coalesce(o.made_to_order OR o.stock >= l.quantity, false) AS available
         FROM cart_lines l JOIN catalog_products p ON p.id = l.product_id
         LEFT JOIN catalog_product_variants v ON v.id = l.variant_id
         LEFT JOIN catalog_sellable_offers o ON o.product_id = l.product_id
            AND o.variant_id IS NOT DISTINCT FROM l.variant_id
         LEFT JOIN effective_membership($1) m ON true
         WHERE l.user_id = $1 ORDER BY l.updated_at DESC, l.id",
    )
    .bind(user)
    .fetch_all(db)
    .await?)
}

async fn read(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    let lines = lines(&db, user).await?;
    let saved_offers: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT kind,source_id FROM cart_saved_offers WHERE user_id=$1 ORDER BY added_at,kind,source_id",
    ).bind(user).fetch_all(&db).await?;
    let saved_offers: Vec<_> = saved_offers
        .into_iter()
        .map(|(kind, source_id)| json!({"kind":kind,"source_id":source_id}))
        .collect();
    let subtotal: i64 = lines
        .iter()
        .filter(|line| line.available)
        .map(|line| line.unit_cents.unwrap_or_default() * i64::from(line.quantity))
        .sum();
    Ok((
        [("cache-control", "no-store")],
        Json(json!({"items": lines, "saved_offers":saved_offers, "subtotal_cents": subtotal, "currency": "CAD"})),
    )
        .into_response())
}

pub(super) async fn lock_account(tx: &mut Transaction<'_, Postgres>, user: Uuid) -> Result<()> {
    sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
        .bind(user)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

async fn update(db: &PgPool, user: Uuid, product: Uuid, item: Item) -> Result<()> {
    if !(0..=MAX_QUANTITY).contains(&item.quantity) {
        return Err(bad());
    }

    let mut tx = db.begin().await?;
    lock_account(&mut tx, user).await?;
    if item.quantity == 0 {
        sqlx::query(
            "DELETE FROM cart_lines
             WHERE user_id = $1 AND product_id = $2 AND variant_id IS NOT DISTINCT FROM $3",
        )
        .bind(user)
        .bind(product)
        .bind(item.variant_id)
        .execute(&mut *tx)
        .await?;
    } else {
        let available: Option<bool> = sqlx::query_scalar(
            "SELECT made_to_order OR stock >= $3 FROM catalog_sellable_offers
             WHERE product_id = $1 AND variant_id IS NOT DISTINCT FROM $2",
        )
        .bind(product)
        .bind(item.variant_id)
        .bind(item.quantity)
        .fetch_optional(&mut *tx)
        .await?;
        if available != Some(true) {
            return Err(Error(
                StatusCode::CONFLICT,
                "This option or quantity is unavailable",
            ));
        }
        let can_save: bool = sqlx::query_scalar(
            "SELECT count(*) < $4 OR
                    coalesce(bool_or(product_id = $2 AND variant_id IS NOT DISTINCT FROM $3), false)
             FROM cart_lines WHERE user_id = $1",
        )
        .bind(user)
        .bind(product)
        .bind(item.variant_id)
        .bind(MAX_LINES)
        .fetch_one(&mut *tx)
        .await?;
        if !can_save {
            return Err(Error(
                StatusCode::CONFLICT,
                "Your cart has reached its item limit",
            ));
        }
        sqlx::query(
            "INSERT INTO cart_lines(id, user_id, product_id, variant_id, quantity)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (user_id, product_id, variant_id)
             DO UPDATE SET quantity = EXCLUDED.quantity, updated_at = now()",
        )
        .bind(Uuid::new_v4())
        .bind(user)
        .bind(product)
        .bind(item.variant_id)
        .bind(item.quantity)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Json(item): Json<Item>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (user, _, _) = customer(&db, &h).await?;
    update(&db, user, product, item).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_offer(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((kind, id)): Path<(String, Uuid)>,
    Json(input): Json<SaveOffer>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (user, _, _) = customer(&db, &h).await?;
    let mut tx = db.begin().await?;
    lock_account(&mut tx, user).await?;
    if input.saved {
        match kind.as_str() {
            "customization" => {
                customize::collection::terms(&mut tx, user, id).await?;
            }
            "manufacturing" => {
                studio::services::payable(&mut tx, id, user).await?;
            }
            "public_digital" | "private_digital" => {
                studio::digital_sales::eligible_offer(&mut tx, user, id, kind == "public_digital")
                    .await?;
            }
            _ => return Err(bad()),
        }
        let already_purchased: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commerce_quote_purchases
            WHERE user_id=$1 AND (($2='customization' AND catalog_request_id=$3) OR ($2='manufacturing' AND studio_quote_id=$3)))")
            .bind(user).bind(&kind).bind(id).fetch_one(&mut *tx).await?;
        if already_purchased {
            return Err(Error(
                StatusCode::CONFLICT,
                "This quotation already has an order",
            ));
        }
        let can_save: bool = sqlx::query_scalar(
            "SELECT count(*) < $4 OR coalesce(bool_or(kind=$2 AND source_id=$3),false)
            FROM cart_saved_offers WHERE user_id=$1",
        )
        .bind(user)
        .bind(&kind)
        .bind(id)
        .bind(MAX_LINES)
        .fetch_one(&mut *tx)
        .await?;
        if !can_save {
            return Err(Error(
                StatusCode::CONFLICT,
                "Your saved offers have reached their item limit",
            ));
        }
        sqlx::query("INSERT INTO cart_saved_offers(user_id,kind,source_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(user).bind(&kind).bind(id).execute(&mut *tx).await?;
    } else {
        sqlx::query("DELETE FROM cart_saved_offers WHERE user_id=$1 AND kind=$2 AND source_id=$3")
            .bind(user)
            .bind(&kind)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_purchased(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    kind: &str,
    source: Uuid,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM cart_saved_offers s USING commerce_orders o
        WHERE o.id=$1 AND s.user_id=o.user_id AND s.kind=$2 AND s.source_id=$3",
    )
    .bind(order)
    .bind(kind)
    .bind(source)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/cart", get(read))
        .route("/api/cart/items/{product}", put(save))
        .route("/api/cart/offers/{kind}/{id}", put(save_offer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires an isolated PostgreSQL instance in DATABASE_URL"]
    async fn cart_is_owned_and_reprices_without_allocating_stock(pool: PgPool) {
        let buyer = Uuid::new_v4();
        let stranger = Uuid::new_v4();
        let category = Uuid::new_v4();
        let product = Uuid::new_v4();
        let variant = Uuid::new_v4();
        for (user, email) in [(buyer, "one@example.test"), (stranger, "two@example.test")] {
            sqlx::query("INSERT INTO users(id, email, password_hash, display_name) VALUES ($1, $2, 'unused', 'Test')")
                .bind(user).bind(email).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO catalog_categories (id, name) VALUES ($1, 'Stands')")
            .bind(category)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO catalog_products (
                id, category_id, name, slug, description, sku, price_cents, sale_cents, stock,
                made_to_order, published, material, color, height_mm, width_mm, depth_mm, weight_g
             ) VALUES ($1, $2, 'Stand', 'stand', '', 'STAND', 2000, 1800, 1,
                       false, true, 'PLA', 'Black', 120, 55, 80, 105)",
        )
        .bind(product)
        .bind(category)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO catalog_product_variants (id, product_id, name, sku, stock, made_to_order)
             VALUES ($1, $2, 'White', 'STAND-W', 0, true)",
        )
        .bind(variant)
        .bind(product)
        .execute(&pool)
        .await
        .unwrap();

        let standard = |quantity| Item {
            variant_id: None,
            quantity,
        };
        let custom = |quantity| Item {
            variant_id: Some(variant),
            quantity,
        };
        assert_eq!(
            update(&pool, buyer, product, standard(2))
                .await
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        let (a, b) = tokio::join!(
            update(&pool, buyer, product, standard(1)),
            update(&pool, buyer, product, standard(1)),
        );
        a.unwrap();
        b.unwrap();
        update(&pool, buyer, product, custom(5)).await.unwrap();
        assert_eq!(lines(&pool, buyer).await.unwrap().len(), 2);
        assert!(lines(&pool, stranger).await.unwrap().is_empty());

        sqlx::query("UPDATE catalog_products SET sale_cents = 1700, stock = 0 WHERE id = $1")
            .bind(product)
            .execute(&pool)
            .await
            .unwrap();
        let cart = lines(&pool, buyer).await.unwrap();
        let made = cart
            .iter()
            .find(|line| line.variant_id == Some(variant))
            .unwrap();
        assert!(made.available);
        assert_eq!(made.unit_cents, Some(1700));
        let stocked = cart.iter().find(|line| line.variant_id.is_none()).unwrap();
        assert!(!stocked.available);

        update(&pool, stranger, product, standard(0)).await.unwrap();
        assert_eq!(lines(&pool, buyer).await.unwrap().len(), 2);
        update(&pool, buyer, product, standard(0)).await.unwrap();
        assert_eq!(lines(&pool, buyer).await.unwrap().len(), 1);

        let result = read(State(pool), HeaderMap::new()).await.unwrap_err();
        assert_eq!(result.0, StatusCode::UNAUTHORIZED);
    }
}

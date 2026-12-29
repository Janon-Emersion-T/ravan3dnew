use super::*;
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction};

#[derive(FromRow, Serialize)]
pub(super) struct Policy {
    pub(super) enabled: bool,
    pub revision: i64,
    pub location: String,
    pub instructions: String,
    pub tax_basis_points: i32,
    pub hold_hours: i32,
}

#[derive(Deserialize)]
struct PolicyInput {
    enabled: bool,
    location: String,
    instructions: String,
    tax_basis_points: i32,
    hold_hours: i32,
}

#[derive(Deserialize)]
struct Confirmation {
    key: Uuid,
    revision: i64,
    total_cents: i64,
    offer_version: String,
}

#[derive(Clone, FromRow, Serialize)]
pub(super) struct Offer {
    pub(super) product_id: Uuid,
    variant_id: Option<Uuid>,
    pub quantity: i32,
    pub(super) unit_cents: Option<i64>,
    pub(super) floor_cents: i64,
    made_to_order: Option<bool>,
    stock: Option<i32>,
    pub specification: Option<String>,
}

const POLICY_COLUMNS: &str = "SELECT enabled, revision, location, instructions, tax_basis_points,
    hold_hours FROM collection_policy";

async fn policy(db: &PgPool) -> Result<Policy> {
    Ok(sqlx::query_as(POLICY_COLUMNS).fetch_one(db).await?)
}

pub(super) async fn offers(tx: &mut Transaction<'_, Postgres>, user: Uuid) -> Result<Vec<Offer>> {
    Ok(sqlx::query_as(
        "SELECT l.product_id, l.variant_id, l.quantity,
                CASE WHEN o.unit_cents IS NOT NULL THEN greatest(o.floor_cents,membership_unit_cents(o.unit_cents,
                    CASE WHEN o.membership_discount THEN coalesce(m.discount_basis_points,0) ELSE 0 END)) END AS unit_cents,
                o.stock,o.made_to_order,coalesce(o.floor_cents,0) AS floor_cents,
                CASE WHEN o.product_id IS NOT NULL THEN
                     jsonb_build_object('name', o.name, 'sku', o.sku, 'variant_name', o.variant_name,
                        'material', o.material, 'color', o.color, 'finish', o.finish,
                        'strength', o.strength, 'height_mm', o.height_mm, 'width_mm', o.width_mm,
                        'depth_mm', o.depth_mm, 'weight_g', o.weight_g,
                        'original_unit_cents',o.unit_cents,'membership_discount_basis_points',CASE WHEN o.membership_discount THEN coalesce(m.discount_basis_points,0) ELSE 0 END,
                        'made_to_order', o.made_to_order)::text
                END AS specification
         FROM cart_lines l LEFT JOIN catalog_sellable_offers o ON o.product_id = l.product_id
            AND o.variant_id IS NOT DISTINCT FROM l.variant_id
         LEFT JOIN effective_membership($1) m ON true
         WHERE l.user_id = $1 ORDER BY l.product_id, l.variant_id NULLS FIRST",
    )
    .bind(user)
    .fetch_all(&mut **tx)
    .await?)
}

pub(super) fn subtotal(items: &[Offer]) -> Result<i64> {
    if items.is_empty() {
        return Err(Error(StatusCode::CONFLICT, "Your cart is empty"));
    }
    let mut subtotal = 0;
    for item in items {
        let price = item.unit_cents.ok_or(Error(
            StatusCode::CONFLICT,
            "An item is no longer available",
        ))?;
        if item.made_to_order != Some(true) && item.stock.unwrap_or(0) < item.quantity {
            return Err(Error(
                StatusCode::CONFLICT,
                "An item has insufficient stock",
            ));
        }
        let line_total = price
            .checked_mul(i64::from(item.quantity))
            .ok_or(Error(StatusCode::CONFLICT, "This cart total is too large"))?;
        subtotal = i64::checked_add(subtotal, line_total)
            .ok_or(Error(StatusCode::CONFLICT, "This cart total is too large"))?;
    }
    Ok(subtotal)
}

fn quote(
    items: &[Offer],
    policy: &Policy,
    promo: Option<&promotions::Applied>,
) -> Result<(i64, i64, i64)> {
    let subtotal = subtotal(items)? - promo.map_or(0, |p| p.discount_cents);
    let (tax, total) = collection_tax(subtotal, policy)?;
    Ok((subtotal, tax, total))
}

pub(super) fn collection_tax(subtotal: i64, policy: &Policy) -> Result<(i64, i64)> {
    if !policy.enabled {
        return Err(Error(
            StatusCode::CONFLICT,
            "Collection checkout is unavailable",
        ));
    }
    let tax = (i128::from(subtotal) * i128::from(policy.tax_basis_points) + 5_000) / 10_000;
    let tax = tax as i64;
    let total = subtotal
        .checked_add(tax)
        .ok_or(Error(StatusCode::CONFLICT, "This cart total is too large"))?;
    Ok((tax, total))
}

fn offer_version(items: &[Offer], promo: Option<&promotions::Applied>) -> Result<String> {
    let encoded = serde_json::to_vec(&(items, promo))
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "Cannot prepare checkout"))?;
    Ok(Sha256::digest(encoded)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn preview(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    let policy = policy(&db).await?;
    let mut tx = db.begin().await?;
    let items = offers(&mut tx, user).await?;
    subtotal(&items)?;
    let promo = promotions::review(&mut tx, user, &items, false, false).await?;
    let (subtotal, tax, total) = quote(&items, &policy, promo.as_ref())?;
    Ok((
        [("cache-control", "no-store")],
        Json(
            json!({"revision": policy.revision, "subtotal_cents": subtotal, "tax_cents": tax,
                    "total_cents": total, "currency": "CAD", "location": policy.location,
                    "instructions": policy.instructions, "hold_hours": policy.hold_hours,
                    "promotion":promo,"offer_version": offer_version(&items,promo.as_ref())?}),
        ),
    )
        .into_response())
}

pub(super) async fn collection_policy(tx: &mut Transaction<'_, Postgres>) -> Result<Policy> {
    Ok(sqlx::query_as(
        "SELECT enabled, revision, location, instructions, tax_basis_points, hold_hours
         FROM collection_policy FOR SHARE",
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn lock_inventory(tx: &mut Transaction<'_, Postgres>, user: Uuid) -> Result<()> {
    sqlx::query(
        "SELECT p.id FROM catalog_products p
         WHERE EXISTS (SELECT 1 FROM cart_lines l WHERE l.product_id = p.id AND l.user_id = $1)
         ORDER BY p.id FOR UPDATE",
    )
    .bind(user)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        "SELECT v.id FROM catalog_product_variants v
         WHERE EXISTS (SELECT 1 FROM cart_lines l WHERE l.variant_id = v.id AND l.user_id = $1)
         ORDER BY v.id FOR UPDATE",
    )
    .bind(user)
    .fetch_all(&mut **tx)
    .await?;
    Ok(())
}

async fn place(db: &PgPool, user: Uuid, request: Confirmation) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let previous: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id,CASE WHEN unified_checkout_version IS NULL THEN delivery_method ELSE 'unified' END
         FROM commerce_orders WHERE user_id = $1 AND checkout_key = $2",
    )
    .bind(user)
    .bind(request.key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((order, method)) = previous {
        return if method == "collection" {
            Ok(order)
        } else {
            Err(delivery::CONFLICT)
        };
    }
    lock_inventory(&mut tx, user).await?;
    let policy = collection_policy(&mut tx).await?;
    let items = offers(&mut tx, user).await?;
    subtotal(&items)?;
    let promo = promotions::review(&mut tx, user, &items, false, true).await?;
    let (subtotal, tax, total) = quote(&items, &policy, promo.as_ref())?;
    if total != request.total_cents
        || policy.revision != request.revision
        || offer_version(&items, promo.as_ref())? != request.offer_version
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "The cart or collection policy changed. Review checkout again",
        ));
    }

    let order = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO commerce_orders (
            id, user_id, checkout_key, payment_method, delivery_method, currency, subtotal_cents,
            tax_cents, total_cents, policy_revision, tax_basis_points, location, instructions, expires_at
         ) VALUES ($1,$2,$3,'cash_on_collection','collection','CAD',$4,$5,$6,$7,$8,$9,$10,
                   now() + make_interval(hours => $11))",
    )
    .bind(order)
    .bind(user)
    .bind(request.key)
    .bind(subtotal)
    .bind(tax)
    .bind(total)
    .bind(policy.revision)
    .bind(policy.tax_basis_points)
    .bind(policy.location)
    .bind(policy.instructions)
    .bind(policy.hold_hours)
    .execute(&mut *tx)
    .await?;

    promotions::record(&mut tx, user, order, promo.as_ref()).await?;
    store_lines(
        &mut tx,
        user,
        order,
        promotions::priced_lines(items, promo.as_ref()),
    )
    .await?;
    delivery::record_physical_tax(&mut tx, order, &[("Collection tax", policy.tax_basis_points)], tax).await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    tx.commit().await?;
    Ok(order)
}

pub(super) async fn store_lines(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    order: Uuid,
    items: Vec<Offer>,
) -> Result<()> {
    for item in items {
        let reserve = item.made_to_order != Some(true);
        let line = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO commerce_order_lines (
                id, order_id, product_id, variant_id, origin, quantity, unit_cents,
                stock_reserved, specification
             ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9::jsonb)",
        )
        .bind(line)
        .bind(order)
        .bind(item.product_id)
        .bind(item.variant_id)
        .bind(if item.variant_id.is_some() {
            "catalog_variant"
        } else {
            "catalog_product"
        })
        .bind(item.quantity)
        .bind(item.unit_cents)
        .bind(reserve)
        .bind(item.specification)
        .execute(&mut **tx)
        .await?;
        if reserve {
            sqlx::query("SELECT reserve_finished_stock_at_locations($1)")
                .bind(line)
                .execute(&mut **tx)
                .await?;
            if let Some(variant) = item.variant_id {
                sqlx::query("UPDATE catalog_product_variants SET stock = stock - $2 WHERE id = $1")
                    .bind(variant)
                    .bind(item.quantity)
                    .execute(&mut **tx)
                    .await?;
            } else {
                sqlx::query("UPDATE catalog_products SET stock = stock - $2 WHERE id = $1")
                    .bind(item.product_id)
                    .bind(item.quantity)
                    .execute(&mut **tx)
                    .await?;
            }
        }
    }
    sqlx::query("DELETE FROM cart_lines WHERE user_id = $1")
        .bind(user)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(request): Json<Confirmation>,
) -> Result<Json<serde_json::Value>> {
    origin(&h)?;
    let (user, _, _) = customer(&db, &h).await?;
    let id = place(&db, user, request).await?;
    Ok(Json(json!({"id": id})))
}

async fn read_policy(State(db): State<PgPool>, h: HeaderMap) -> Result<Json<Policy>> {
    staff::permission(&db, &h, "commerce.configure").await?;
    Ok(Json(policy(&db).await?))
}

async fn save_policy(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<PolicyInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    let location = input.location.trim();
    let instructions = input.instructions.trim();
    if (input.enabled && location.is_empty())
        || location.len() > 500
        || instructions.len() > 3000
        || !(0..=3000).contains(&input.tax_basis_points)
        || !(1..=720).contains(&input.hold_hours)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let revision: i64 = sqlx::query_scalar(
        "UPDATE collection_policy SET enabled = $1, revision = revision + 1, location = $2,
                instructions = $3, tax_basis_points = $4, hold_hours = $5 RETURNING revision",
    )
    .bind(input.enabled)
    .bind(location)
    .bind(instructions)
    .bind(input.tax_basis_points)
    .bind(input.hold_hours)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id, event, details)
         VALUES ($1, 'commerce.collection.configure', jsonb_build_object('revision', $2::bigint))",
    )
    .bind(actor)
    .bind(revision)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/checkout/collection", get(preview).post(confirm))
        .route(
            "/api/admin/commerce/collection",
            get(read_policy).post(save_policy),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn confirmation(db: &PgPool, user: Uuid) -> Confirmation {
        let mut tx = db.begin().await.unwrap();
        let policy = policy(db).await.unwrap();
        let offers = offers(&mut tx, user).await.unwrap();
        let (_, _, total_cents) = quote(&offers, &policy, None).unwrap();
        Confirmation {
            key: Uuid::new_v4(),
            revision: policy.revision,
            total_cents,
            offer_version: offer_version(&offers, None).unwrap(),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires an isolated PostgreSQL instance in DATABASE_URL"]
    async fn collection_checkout_reserves_stock_and_is_idempotent(pool: PgPool) {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let category = Uuid::new_v4();
        let product = Uuid::new_v4();
        for (user, address) in [(first, "alice@example.test"), (second, "bob@example.test")] {
            sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,'unused','Test')")
                .bind(user).bind(address).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Test')")
            .bind(category)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO catalog_products (
                id, category_id, name, slug, description, sku, price_cents, stock,
                made_to_order, published, material, color, height_mm, width_mm, depth_mm, weight_g
             ) VALUES ($1,$2,'Stand','stand','','STAND',2000,1,false,true,'PLA','Blue',120,55,80,105)",
        ).bind(product).bind(category).execute(&pool).await.unwrap();
        let location = Uuid::new_v4();
        sqlx::query("INSERT INTO finished_stock_locations VALUES($1,'Fixture shelf')")
            .bind(location).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO finished_stock_location_balances VALUES($1,$2,NULL,1)")
            .bind(location).bind(product).execute(&pool).await.unwrap();
        let location_stock = || async {
            sqlx::query_scalar::<_, i32>("SELECT quantity FROM finished_stock_location_balances WHERE location_id=$1")
                .bind(location).fetch_one(&pool).await.unwrap()
        };
        assert!(sqlx::query("UPDATE catalog_products SET stock=0 WHERE id=$1")
            .bind(product).execute(&pool).await.is_err());
        for user in [first, second] {
            sqlx::query(
                "INSERT INTO cart_lines(id,user_id,product_id,quantity) VALUES($1,$2,$3,1)",
            )
            .bind(Uuid::new_v4())
            .bind(user)
            .bind(product)
            .execute(&pool)
            .await
            .unwrap();
        }

        let mut tx = pool.begin().await.unwrap();
        let disabled = policy(&pool).await.unwrap();
        assert_eq!(
            quote(&offers(&mut tx, first).await.unwrap(), &disabled, None)
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        tx.rollback().await.unwrap();
        sqlx::query("UPDATE collection_policy SET enabled=true, tax_basis_points=1300, location='Test pickup'")
            .execute(&pool).await.unwrap();
        let a = confirmation(&pool, first).await;
        let b = confirmation(&pool, second).await;
        assert_eq!(a.total_cents, 2260);
        let (a_key, b_key) = (a.key, b.key);
        let (one, two) = tokio::join!(place(&pool, first, a), place(&pool, second, b));
        let (id, winner, loser, key) = match (one, two) {
            (Ok(id), Err(Error(StatusCode::CONFLICT, _))) => (id, first, second, a_key),
            (Err(Error(StatusCode::CONFLICT, _)), Ok(id)) => (id, second, first, b_key),
            result => panic!("Expected exactly one order, received {result:?}"),
        };
        let retry = Confirmation {
            key,
            revision: 0,
            total_cents: 0,
            offer_version: String::new(),
        };
        assert_eq!(place(&pool, winner, retry).await.unwrap(), id);
        assert_eq!(
            orders::order_detail(&pool, Some(loser), id)
                .await
                .unwrap_err()
                .0,
            StatusCode::NOT_FOUND
        );
        let Json(unpaid) = orders::order_detail(&pool, Some(winner), id).await.unwrap();
        assert_eq!(unpaid["status"], "awaiting_payment");
        assert_eq!(location_stock().await, 0);
        assert!(unpaid["items"][0]["stock_locations"].is_null());
        let Json(staff_view) = orders::order_detail(&pool, None, id).await.unwrap();
        assert_eq!(staff_view["items"][0]["stock_locations"][0]["name"], "Fixture shelf");
        assert_eq!(staff_view["items"][0]["stock_locations"][0]["quantity"], 1);
        assert_eq!(unpaid["tax_cents"], 260);
        assert_eq!(unpaid["items"][0]["specification"]["color"], "Blue");

        sqlx::query("UPDATE catalog_products SET color='White' WHERE id=$1")
            .bind(product)
            .execute(&pool)
            .await
            .unwrap();
        let Json(frozen) = orders::order_detail(&pool, Some(winner), id).await.unwrap();
        assert_eq!(frozen["items"][0]["specification"]["color"], "Blue");
        for _ in 0..2 {
            orders::transition(&pool, id, orders::Action::Cancel, winner, Some(winner))
                .await
                .unwrap();
        }
        let stock: i32 = sqlx::query_scalar("SELECT stock FROM catalog_products WHERE id=$1")
            .bind(product)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stock, 1);
        assert_eq!(location_stock().await, 1);

        let next = confirmation(&pool, loser).await;
        let overdue = place(&pool, loser, next).await.unwrap();
        sqlx::query(
            "UPDATE commerce_orders SET expires_at = now() - interval '1 second' WHERE id=$1",
        )
        .bind(overdue)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            orders::transition(&pool, overdue, orders::Action::ConfirmPayment, winner, None)
                .await
                .unwrap_err()
                .0,
            StatusCode::CONFLICT,
        );
        assert!(orders::expire_one(&pool).await.unwrap());
        assert!(!orders::expire_one(&pool).await.unwrap());
        let Json(expired) = orders::order_detail(&pool, Some(loser), overdue)
            .await
            .unwrap();
        assert_eq!(expired["status"], "expired");
        assert_eq!(location_stock().await, 1);
    }
}

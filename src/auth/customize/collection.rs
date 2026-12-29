use super::*;
use axum::extract::Query;
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};

const NO_QUOTE: Error = Error(
    StatusCode::NOT_FOUND,
    "Current customization quote unavailable",
);
const RECHECK: Error = Error(
    StatusCode::CONFLICT,
    "Review the updated customization quote again",
);

#[derive(FromRow, Serialize)]
pub(in crate::auth) struct Quote {
    product_id: Uuid,
    variant_id: Option<Uuid>,
    reviewed_at: DateTime<Utc>,
    quote_expires_at: DateTime<Utc>,
    pub(in crate::auth) quoted_cents: i64,
    pub(in crate::auth) quote_floor_cents: i64,
    pub(in crate::auth) snapshot: String,
}

pub(in crate::auth) async fn terms(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Quote> {
    sqlx::query_as(
        "SELECT product_id,variant_id,reviewed_at,quote_expires_at,quoted_cents,quote_floor_cents,snapshot::text
         FROM catalog_customization_requests WHERE user_id=$1 AND id=$2 AND status='quoted'
         AND quote_expires_at>clock_timestamp() FOR SHARE",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(NO_QUOTE)
}

#[derive(Deserialize)]
struct Confirm {
    revision: i64,
    quote_version: DateTime<Utc>,
    total_cents: i64,
    promo_code: Option<String>,
    promotion_version: Option<String>,
}

#[derive(Deserialize)]
struct Selection {
    promo_code: Option<String>,
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(selection): Query<Selection>,
) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let quote = terms(&mut tx, user, id).await?;
    let policy = checkout::collection_policy(&mut tx).await?;
    let promotion = promotions::review_service_price(
        &mut tx,
        user,
        promotions::Service::Customized,
        selection.promo_code.as_deref(),
        promotions::ServicePrice {
            subtotal: quote.quoted_cents,
            floor: quote.quote_floor_cents,
            membership_discount: false,
        },
        false,
    )
    .await?;
    let subtotal = quote.quoted_cents
        - promotion
            .as_ref()
            .map_or(0, |promotion| promotion.discount_cents);
    let (tax, total) = checkout::collection_tax(subtotal, &policy)?;
    Ok(delivery::private(
        json!({"subtotal_cents":subtotal,"tax_cents":tax,"total_cents":total,
        "location":policy.location,"instructions":policy.instructions,"revision":policy.revision,
        "quote_version":quote.reviewed_at,"expires_at":quote.quote_expires_at,"currency":"CAD",
        "promotion":promotion,"promotion_version":promotions::version(promotion.as_ref())?}),
    ))
}

async fn place(db: &PgPool, user: Uuid, id: Uuid, request: Confirm) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let existing = sqlx::query_scalar(
        "SELECT order_id FROM commerce_quote_purchases WHERE user_id=$1 AND catalog_request_id=$2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(order) = existing {
        return Ok(order);
    }
    let quote = terms(&mut tx, user, id).await?;
    let policy = checkout::collection_policy(&mut tx).await?;
    let promotion = promotions::review_service_price(
        &mut tx,
        user,
        promotions::Service::Customized,
        request.promo_code.as_deref(),
        promotions::ServicePrice {
            subtotal: quote.quoted_cents,
            floor: quote.quote_floor_cents,
            membership_discount: false,
        },
        true,
    )
    .await?;
    let subtotal = quote.quoted_cents
        - promotion
            .as_ref()
            .map_or(0, |promotion| promotion.discount_cents);
    let (tax, total) = checkout::collection_tax(subtotal, &policy)?;
    if request.promotion_version != promotions::version(promotion.as_ref())?
        || request.revision != policy.revision
        || request.quote_version != quote.reviewed_at
        || request.total_cents != total
    {
        return Err(RECHECK);
    }
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,catalog_request_id,payment_method,delivery_method,currency,
        subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at)
        VALUES($1,$2,$1,$3,'cash_on_collection','collection','CAD',$4,$5,$6,$7,$8,$9,$10,now()+make_interval(hours=>$11))")
        .bind(order).bind(user).bind(id).bind(subtotal).bind(tax).bind(total)
        .bind(policy.revision).bind(policy.tax_basis_points).bind(policy.location)
        .bind(policy.instructions).bind(policy.hold_hours).execute(&mut *tx).await?;
    store_lines(&mut tx, order, id, &quote, subtotal).await?;
    delivery::record_physical_tax(&mut tx, order, &[("Collection tax", policy.tax_basis_points)], tax).await?;
    promotions::record_redemption(&mut tx, user, order, promotion.as_ref()).await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    if total == 0 {
        orders::set_status(&mut tx, order, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(order)
}

pub(in crate::auth) async fn store_lines(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    id: Uuid,
    quote: &Quote,
    subtotal: i64,
) -> Result<()> {
    let spec: Value = serde_json::from_str(&quote.snapshot).map_err(|_| RECHECK)?;
    let quantity = spec["quantity"]
        .as_i64()
        .filter(|n| (1..=99).contains(n))
        .ok_or(RECHECK)?;
    let unit = subtotal / quantity;
    let remainder = subtotal % quantity;
    let line = json!({"name":spec["product"],"sku":spec["sku"],"variant_name":null,"made_to_order":true,
        "customization_request":id,"quote_version":quote.reviewed_at,"requested":spec});
    let purchase: Uuid = sqlx::query_scalar(
        "INSERT INTO commerce_quote_purchases(order_id,user_id,catalog_request_id)
         SELECT id,user_id,$2 FROM commerce_orders WHERE id=$1 RETURNING commerce_quote_purchases.id",
    )
    .bind(order)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    for (count, price) in [(quantity - remainder, unit), (remainder, unit + 1)] {
        if count == 0 {
            continue;
        }
        sqlx::query("INSERT INTO commerce_order_lines(id,order_id,product_id,variant_id,origin,quantity,unit_cents,stock_reserved,specification,quote_purchase_id)
            VALUES($1,$2,$3,$4,'catalog_customized',$5,$6,false,$7::jsonb,$8)")
            .bind(Uuid::new_v4()).bind(order).bind(quote.product_id).bind(quote.variant_id)
            .bind(count as i32).bind(price).bind(line.to_string()).bind(purchase).execute(&mut **tx).await?;
    }
    cart::remove_purchased(tx, order, "customization", id).await?;
    Ok(())
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    Ok(delivery::private(
        json!({"id":place(&db,user,id,input).await?}),
    ))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/customization/requests/{id}/collection",
        get(preview).post(confirm),
    )
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn quoted_custom_order_uses_the_existing_order_and_preserves_cents(pool: PgPool) {
    let user = Uuid::new_v4();
    let stranger = Uuid::new_v4();
    let category = Uuid::new_v4();
    let product = Uuid::new_v4();
    let request = Uuid::new_v4();
    for (id, label) in [(user, "owner"), (stranger, "stranger")] {
        sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,'unused','Fixture')")
            .bind(id).bind(format!("{label}@example.test")).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Custom fixtures')")
        .bind(category)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_products(id,category_id,name,description,slug,sku,price_cents,stock,
        made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g)
        VALUES($1,$2,'Fixture','','quote-fixture','QUO',2000,2,false,true,'PLA','Blue',100,90,80,400)")
        .bind(product).bind(category).execute(&pool).await.unwrap();
    let version:DateTime<Utc>=sqlx::query_scalar("INSERT INTO catalog_customization_requests(
        id,user_id,product_id,rules_revision,snapshot,status,quoted_cents,reviewed_at,quote_expires_at)
        VALUES($1,$2,$3,1,'{\"product\":\"Tray\",\"sku\":\"QUO\",\"quantity\":3}','quoted',1000,now(),now()+interval '1 day')
        RETURNING reviewed_at").bind(request).bind(user).bind(product).fetch_one(&pool).await.unwrap();
    sqlx::query(
        "UPDATE collection_policy SET enabled=true,tax_basis_points=500,location='Test collection'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let confirmation = || Confirm {
        revision: 1,
        quote_version: version,
        total_cents: 1050,
        promo_code: None,
        promotion_version: None,
    };
    assert!(
        place(&pool, stranger, request, confirmation())
            .await
            .is_err()
    );
    assert!(
        place(
            &pool,
            user,
            request,
            Confirm {
                total_cents: 1000,
                ..confirmation()
            }
        )
        .await
        .is_err()
    );
    let (first, second) = tokio::join!(
        place(&pool, user, request, confirmation()),
        place(&pool, user, request, confirmation())
    );
    let id = first.unwrap();
    assert_eq!(second.unwrap(), id);
    let (units,subtotal):(i64,i64)=sqlx::query_as("SELECT sum(quantity)::bigint,sum(quantity*unit_cents)::bigint
        FROM commerce_order_lines WHERE order_id=$1 AND origin='catalog_customized' AND NOT stock_reserved")
        .bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!((units, subtotal), (3, 1000));
    let (purchase, count): (Uuid, i64) = sqlx::query_as(
        "SELECT p.id,count(l.id) FROM commerce_quote_purchases p
         JOIN commerce_order_lines l ON l.quote_purchase_id=p.id AND l.order_id=p.order_id
         WHERE p.catalog_request_id=$1 AND p.order_id=$2 GROUP BY p.id",
    )
    .bind(request)
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_ne!(purchase, Uuid::nil());
    assert_eq!(count, 2);
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT stock FROM catalog_products WHERE id=$1")
            .bind(product)
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM studio_usage WHERE user_id=$1")
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

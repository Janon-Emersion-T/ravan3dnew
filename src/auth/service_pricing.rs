use super::*;
use serde::Serialize;
use serde_json::Value;

#[derive(Deserialize, Serialize)]
pub(super) struct Pricing {
    base_cents: i64,
    policy: Value,
    override_cents: Option<i64>,
    reason: String,
}

pub(super) async fn configure(
    db: &PgPool,
    h: &HeaderMap,
    input: Option<&Pricing>,
    fixed: i64,
) -> Result<(i64, i64, bool)> {
    let Some(request) = input else {
        return Ok((fixed, 0, false));
    };
    staff::permission(db, h, "commerce.pricing.manage").await?;
    order_expenses::text(&request.reason, 1000)?;
    if !(0..=100_000_000).contains(&request.base_cents) {
        return Err(bad());
    }
    manufacturing::pricing::retail_price(
        request.policy.clone(),
        request.base_cents,
        request.override_cents,
    )
}

pub(super) async fn member_price(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    price: i64,
    floor: i64,
    enabled: bool,
) -> Result<promotions::ServicePrice> {
    let subtotal = if enabled {
        sqlx::query_scalar(
            "SELECT greatest($2::bigint,membership_unit_cents($3,coalesce(
            (SELECT discount_basis_points FROM effective_membership($1)),0)))",
        )
        .bind(user)
        .bind(floor)
        .bind(price)
        .fetch_one(&mut **tx)
        .await?
    } else {
        price
    };
    Ok(promotions::ServicePrice {
        subtotal,
        floor,
        membership_discount: subtotal < price,
    })
}

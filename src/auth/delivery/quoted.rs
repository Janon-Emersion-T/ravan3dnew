use super::*;
use crate::auth::{customize::collection, studio::services};

pub(super) enum Lines {
    Cart(Vec<checkout::Offer>),
    Customization(Uuid, collection::Quote),
    Studio(Uuid, services::Payable),
}

impl Lines {
    pub(super) async fn load(
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        selection: &Selection,
        reserve: bool,
    ) -> Result<Self> {
        match (selection.customization, selection.manufacturing) {
            (Some(id), None) => Ok(Self::Customization(
                id,
                collection::terms(tx, user, id).await?,
            )),
            (None, Some(id)) => Ok(Self::Studio(id, services::payable(tx, id, user).await?)),
            (None, None) if selection.promo_code.is_none() => {
                if reserve {
                    checkout::lock_inventory(tx, user).await?;
                }
                Ok(Self::Cart(checkout::offers(tx, user).await?))
            }
            _ => Err(bad()),
        }
    }

    pub(super) async fn review(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        selection: Selection,
        policy: &Policy,
        reserve: bool,
    ) -> Result<(DeliveryQuote, String)> {
        let code = selection.promo_code.as_deref();
        let (amount, promotion, parcels, source) = match self {
            Self::Cart(items) => {
                let review = quote(tx, user, selection, policy, items, reserve).await?;
                let hash = version(items, &review)?;
                return Ok((review, hash));
            }
            Self::Customization(id, q) => {
                let spec = decode(&q.snapshot)?;
                let dimensions = spec["dimensions_mm"]
                    .as_array()
                    .filter(|v| v.len() == 3)
                    .ok_or(CONFLICT)?;
                let size = ItemSize {
                    length_mm: None,
                    height_mm: dimensions[0].as_i64().ok_or(CONFLICT)?,
                    width_mm: dimensions[1].as_i64().ok_or(CONFLICT)?,
                    depth_mm: dimensions[2].as_i64().ok_or(CONFLICT)?,
                    weight_g: spec["target_weight_g"]
                        .as_i64()
                        .or_else(|| spec["estimated_weight_g"].as_i64())
                        .ok_or(CONFLICT)?,
                };
                let quantity = spec["quantity"]
                    .as_i64()
                    .filter(|n| (1..=99).contains(n))
                    .ok_or(CONFLICT)? as i32;
                let promotion = promotions::review_service_price(
                    tx,
                    user,
                    promotions::Service::Customized,
                    code,
                    promotions::ServicePrice {
                        subtotal: q.quoted_cents,
                        floor: q.quote_floor_cents,
                        membership_discount: false,
                    },
                    reserve,
                )
                .await?;
                (
                    q.quoted_cents,
                    promotion,
                    vec![(size, quantity)],
                    json!({"customization":id,"quote":q}),
                )
            }
            Self::Studio(id, q) => {
                let snapshot = decode(&q.snapshot)?;
                let spec = &snapshot["specification"];
                let weight = snapshot["approved_weight_g"]
                    .as_i64()
                    .or_else(|| spec["weight_g"].as_i64())
                    .ok_or(CONFLICT)?;
                let size = ItemSize {
                    length_mm: None,
                    height_mm: spec["height_mm"].as_i64().ok_or(CONFLICT)?,
                    width_mm: spec["width_mm"].as_i64().ok_or(CONFLICT)?,
                    depth_mm: spec["depth_mm"].as_i64().ok_or(CONFLICT)?,
                    weight_g: weight,
                };
                let quantity = snapshot["quantity"]
                    .as_i64()
                    .filter(|n| (1..=99).contains(n))
                    .ok_or(CONFLICT)? as i32;
                let promotion = services::collection_promotion(tx, user, q, code, reserve).await?;
                (
                    q.amount,
                    promotion,
                    vec![(size, quantity)],
                    json!({"manufacturing":id,"quote":snapshot}),
                )
            }
        };
        let review = calculate(tx, user, selection, policy, amount, promotion, parcels).await?;
        let hash = version(&source, &review)?;
        Ok((review, hash))
    }

    pub(super) async fn store(
        self,
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        order: Uuid,
        review: &DeliveryQuote,
    ) -> Result<()> {
        let subtotal = review.subtotal_cents;
        let promo = review.promotion.as_ref();
        match self {
            Self::Cart(items) => {
                promotions::record(tx, user, order, promo).await?;
                checkout::store_lines(tx, user, order, promotions::priced_lines(items, promo))
                    .await?;
            }
            Self::Customization(id, q) => {
                collection::store_lines(tx, order, id, &q, subtotal).await?
            }
            Self::Studio(id, q) => services::store_line(tx, order, id, &q, subtotal).await?,
        }
        Ok(())
    }
}

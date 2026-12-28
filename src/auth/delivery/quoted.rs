use super::*;
use crate::auth::{customize::collection, studio::services};

pub(super) enum Lines {
    Cart(Vec<checkout::Offer>),
    Quoted(QuotedLines),
}

pub(super) struct QuotedLines {
    source: Quotation,
    cart: Option<Vec<checkout::Offer>>,
    quote_promotion: bool,
}

pub(super) enum Quotation {
    Customization(Uuid, collection::Quote),
    Studio(Uuid, services::Payable),
}

impl Quotation {
    pub(super) async fn promotion(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        code: Option<&str>,
        reserve: bool,
    ) -> Result<Option<promotions::Applied>> {
        match self {
            Self::Customization(_, quote) => {
                promotions::review_service_price(
                    tx,
                    user,
                    promotions::Service::Customized,
                    code,
                    promotions::ServicePrice {
                        subtotal: quote.quoted_cents,
                        floor: quote.quote_floor_cents,
                        membership_discount: false,
                    },
                    reserve,
                )
                .await
            }
            Self::Studio(_, quote) => {
                services::collection_promotion(tx, user, quote, code, reserve).await
            }
        }
    }
    pub(super) fn terms(&self) -> Result<(i64, Value)> {
        match self {
            Self::Customization(id, q) => {
                Ok((q.quoted_cents, json!({"customization":id,"quote":q})))
            }
            Self::Studio(id, q) => Ok((
                q.amount,
                json!({"manufacturing":id,"quote":decode(&q.snapshot)?}),
            )),
        }
    }

    pub(super) fn parcel(&self) -> Result<(ItemSize, i32)> {
        let (size, quantity) = match self {
            Self::Customization(_, q) => {
                let spec = decode(&q.snapshot)?;
                let dimensions = spec["dimensions_mm"]
                    .as_array()
                    .filter(|v| v.len() == 3)
                    .ok_or(CONFLICT)?;
                (
                    ItemSize {
                        length_mm: None,
                        height_mm: dimensions[0].as_i64().ok_or(CONFLICT)?,
                        width_mm: dimensions[1].as_i64().ok_or(CONFLICT)?,
                        depth_mm: dimensions[2].as_i64().ok_or(CONFLICT)?,
                        weight_g: spec["target_weight_g"]
                            .as_i64()
                            .or_else(|| spec["estimated_weight_g"].as_i64())
                            .ok_or(CONFLICT)?,
                    },
                    spec["quantity"].as_i64(),
                )
            }
            Self::Studio(_, q) => {
                let snapshot = decode(&q.snapshot)?;
                let spec = &snapshot["specification"];
                (
                    ItemSize {
                        length_mm: None,
                        height_mm: spec["height_mm"].as_i64().ok_or(CONFLICT)?,
                        width_mm: spec["width_mm"].as_i64().ok_or(CONFLICT)?,
                        depth_mm: spec["depth_mm"].as_i64().ok_or(CONFLICT)?,
                        weight_g: snapshot["approved_weight_g"]
                            .as_i64()
                            .or_else(|| spec["weight_g"].as_i64())
                            .ok_or(CONFLICT)?,
                    },
                    snapshot["quantity"].as_i64(),
                )
            }
        };
        Ok((
            size,
            quantity.filter(|n| (1..=99).contains(n)).ok_or(CONFLICT)? as i32,
        ))
    }

    pub(super) async fn store(
        self,
        tx: &mut Transaction<'_, Postgres>,
        order: Uuid,
        subtotal: i64,
    ) -> Result<()> {
        match self {
            Self::Customization(id, q) => {
                collection::store_lines(tx, order, id, &q, subtotal).await
            }
            Self::Studio(id, q) => services::store_line(tx, order, id, &q, subtotal).await,
        }
    }
}

impl Lines {
    pub(super) async fn load(
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        selection: &Selection,
        reserve: bool,
    ) -> Result<Self> {
        let source = match (selection.customization, selection.manufacturing) {
            (Some(id), None) => {
                Quotation::Customization(id, collection::terms(tx, user, id).await?)
            }
            (None, Some(id)) => Quotation::Studio(id, services::payable(tx, id, user).await?),
            (None, None) if selection.promo_code.is_none() && !selection.include_cart => {
                return Ok(Self::Cart(cart_items(tx, user, reserve).await?));
            }
            _ => return Err(bad()),
        };
        let cart = if selection.include_cart {
            Some(cart_items(tx, user, reserve).await?)
        } else {
            None
        };
        Ok(Self::Quoted(QuotedLines {
            source,
            cart,
            quote_promotion: selection
                .promo_code
                .as_ref()
                .is_some_and(|code| !code.trim().is_empty()),
        }))
    }

    pub(super) async fn review(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        selection: Selection,
        policy: &Policy,
        reserve: bool,
    ) -> Result<(DeliveryQuote, String)> {
        let quoted = match self {
            Self::Quoted(quoted) => quoted,
            Self::Cart(items) => {
                let review = quote(tx, user, selection, policy, items, reserve).await?;
                let hash = version(items, &review)?;
                return Ok((review, hash));
            }
        };
        let code = selection.promo_code.as_deref();
        let (mut amount, source) = quoted.source.terms()?;
        let mut parcels = vec![quoted.source.parcel()?];
        let mut promotion = quoted.source.promotion(tx, user, code, reserve).await?;
        if let Some(items) = &quoted.cart {
            amount = checked(i128::from(amount) + i128::from(checkout::subtotal(items)?))?;
            parcels.extend(cart_parcels(items)?);
            let cart_promotion =
                promotions::review(tx, user, items, true, reserve && !quoted.quote_promotion)
                    .await?;
            if quoted.quote_promotion && cart_promotion.is_some() {
                return Err(Error(
                    StatusCode::CONFLICT,
                    "Remove the cart promotion before applying a quotation promotion",
                ));
            }
            promotion = promotion.or(cart_promotion);
        }
        let review = calculate(tx, user, selection, policy, amount, promotion, parcels).await?;
        let hash = version(&(source, &quoted.cart, quoted.quote_promotion), &review)?;
        Ok((review, hash))
    }

    pub(super) async fn store(
        self,
        tx: &mut Transaction<'_, Postgres>,
        user: Uuid,
        order: Uuid,
        review: &DeliveryQuote,
    ) -> Result<()> {
        let promo = review.promotion.as_ref();
        match self {
            Self::Cart(items) => {
                promotions::record(tx, user, order, promo).await?;
                checkout::store_lines(tx, user, order, promotions::priced_lines(items, promo))
                    .await?;
            }
            Self::Quoted(quoted) => {
                let mut subtotal = review.subtotal_cents;
                if let Some(items) = quoted.cart {
                    let cart_promo = promo.filter(|_| !quoted.quote_promotion);
                    subtotal -= checkout::subtotal(&items)?
                        - cart_promo.map_or(0, |promo| promo.discount_cents);
                    promotions::record(tx, user, order, promo).await?;
                    checkout::store_lines(
                        tx,
                        user,
                        order,
                        promotions::priced_lines(items, cart_promo),
                    )
                    .await?;
                } else {
                    promotions::record_redemption(tx, user, order, promo).await?;
                }
                quoted.source.store(tx, order, subtotal).await?;
            }
        }
        Ok(())
    }
}

async fn cart_items(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    reserve: bool,
) -> Result<Vec<checkout::Offer>> {
    if reserve {
        checkout::lock_inventory(tx, user).await?;
    }
    checkout::offers(tx, user).await
}

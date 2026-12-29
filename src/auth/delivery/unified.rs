use super::*;
use crate::auth::{
    customize::collection,
    studio::{digital_sales, services},
};
use axum::routing::post;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Saved {
    kind: String,
    source_id: Uuid,
}

#[derive(Deserialize, Serialize)]
struct Choice {
    include_cart: bool,
    offers: Vec<Saved>,
    shipping: Option<Uuid>,
    billing: Option<Uuid>,
    service_promotion: Option<ServicePromotion>,
}

#[derive(Deserialize, Serialize)]
struct ServicePromotion {
    target: Saved,
    codes: String,
}

#[derive(Deserialize)]
struct Confirm {
    key: Uuid,
    quote_version: String,
    payment_method: Option<PaymentMethod>,
    choice: Choice,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PaymentMethod {
    CashOnCollection,
    BankTransfer,
    Stripe,
}

impl Review {
    fn manual_method(&self) -> PaymentMethod {
        if self.collection.is_some() {
            PaymentMethod::CashOnCollection
        } else {
            PaymentMethod::BankTransfer
        }
    }

    fn hold_hours(&self) -> i32 {
        self.collection
            .as_ref()
            .map_or(self.policy.hold_hours, |policy| policy.hold_hours)
    }

    fn stripe_has_payable_amount_and_hold(&self) -> bool {
        self.hold_hours() >= 1 && (50..=99_999_999).contains(&self.total)
    }
}

struct Review {
    cart: Vec<checkout::Offer>,
    quotes: Vec<(quoted::Quotation, i64)>,
    digital: Vec<digital_sales::Quote>,
    promotion: Option<promotions::Applied>,
    service_promotion: Option<promotions::Applied>,
    delivery: Option<DeliveryQuote>,
    collection: Option<checkout::Policy>,
    policy: Policy,
    subtotal: i64,
    tax: i64,
    total: i64,
    version: String,
}

impl Review {
    fn shipping(&self) -> i64 {
        self.delivery
            .as_ref()
            .map_or(0, |delivery| delivery.shipping_cents)
    }

    fn tax_rules(&self) -> Vec<(&'static str, i32)> {
        if let Some(delivery) = &self.delivery {
            delivery
                .taxes
                .iter()
                .map(|tax| (tax.name, tax.basis_points))
                .collect()
        } else {
            self.collection
                .iter()
                .map(|policy| ("Collection tax", policy.tax_basis_points))
                .collect()
        }
    }
}

async fn review(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    choice: &mut Choice,
    reserve: bool,
) -> Result<Review> {
    if choice.offers.len() > 50 || (!choice.include_cart && choice.offers.is_empty()) {
        return Err(bad());
    }
    choice.offers.sort();
    if choice.offers.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(bad());
    }
    if choice.service_promotion.as_ref().is_some_and(|promotion| {
        promotion.codes.trim().is_empty() || !choice.offers.contains(&promotion.target)
    }) {
        return Err(bad());
    }
    let policy = policy(tx).await?;
    let cart = if choice.include_cart {
        if reserve {
            checkout::lock_inventory(tx, user).await?;
        }
        checkout::offers(tx, user).await?
    } else {
        Vec::new()
    };
    let mut physical = if choice.include_cart {
        checkout::subtotal(&cart)?
    } else {
        0
    };
    let promotion = if choice.include_cart {
        promotions::review(
            tx,
            user,
            &cart,
            choice.shipping.is_some(),
            reserve && choice.service_promotion.is_none(),
        )
        .await?
    } else {
        None
    };
    if promotion.is_some() && choice.service_promotion.is_some() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Remove the cart promotion before applying a saved-offer promotion",
        ));
    }
    let mut service_promotion = None;
    let mut quotes = Vec::new();
    let mut digital = Vec::new();
    let mut terms = Vec::new();
    for item in &choice.offers {
        let id = item.source_id;
        let codes = choice
            .service_promotion
            .as_ref()
            .filter(|promotion| promotion.target == *item)
            .map(|promotion| promotion.codes.as_str());
        let saved: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cart_saved_offers WHERE user_id=$1 AND kind=$2 AND source_id=$3)")
            .bind(user).bind(&item.kind).bind(id).fetch_one(&mut **tx).await?;
        if !saved {
            return Err(MISSING);
        }
        let quote = match item.kind.as_str() {
            "customization" | "manufacturing" => {
                let consumed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commerce_quote_purchases
                     WHERE user_id=$1 AND (($2='customization' AND catalog_request_id=$3) OR ($2='manufacturing' AND studio_quote_id=$3)))")
                    .bind(user).bind(&item.kind).bind(id).fetch_one(&mut **tx).await?;
                if consumed {
                    return Err(CONFLICT);
                }
                if item.kind == "customization" {
                    quoted::Quotation::Customization(id, collection::terms(tx, user, id).await?)
                } else {
                    quoted::Quotation::Studio(id, services::payable(tx, id, user).await?)
                }
            }
            "public_digital" | "private_digital" => {
                if choice.shipping.is_some() && policy.stripe_tax_check {
                    return Err(Error(
                        StatusCode::CONFLICT,
                        "Mixed digital delivery requires separate provider tax verification",
                    ));
                }
                let billing = choice.billing.or(choice.shipping).ok_or(Error(
                    StatusCode::BAD_REQUEST,
                    "Select a billing address for the digital items",
                ))?;
                let license = digital_sales::quote(
                    tx,
                    user,
                    id,
                    item.kind == "public_digital",
                    digital_sales::Choose {
                        billing,
                        promo_code: codes.map(str::to_owned),
                    },
                    reserve,
                )
                .await?;
                if digital_sales::previous_purchase(tx, user, &license)
                    .await?
                    .is_some()
                {
                    return Err(CONFLICT);
                }
                if codes.is_some() {
                    service_promotion = license.promotion.clone();
                }
                digital.push(license);
                continue;
            }
            _ => return Err(bad()),
        };
        let (mut amount, snapshot) = quote.terms()?;
        if let Some(codes) = codes {
            service_promotion = quote.promotion(tx, user, Some(codes), reserve).await?;
            amount -= service_promotion
                .as_ref()
                .map_or(0, |promotion| promotion.discount_cents);
        }
        physical = checked(i128::from(physical) + i128::from(amount))?;
        quotes.push((quote, amount));
        terms.push(snapshot);
    }
    if cart.is_empty() && quotes.is_empty() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Use digital checkout for an order containing only licenses",
        ));
    }
    let mut delivery = None;
    let mut collection = None;
    let discount = promotion.as_ref().map_or(0, |p| p.discount_cents);
    let net_physical = physical - discount;
    let (physical_tax, shipping_cents) = if let Some(shipping) = choice.shipping {
        if policy.transfer_instructions.trim().is_empty() {
            return Err(CONFLICT);
        }
        let mut parcels = cart_parcels(&cart)?;
        for (quote, _) in &quotes {
            parcels.push(quote.parcel()?);
        }
        let priced = calculate(
            tx,
            user,
            Selection {
                shipping,
                billing: choice.billing,
                customization: None,
                manufacturing: None,
                promo_code: None,
                include_cart: false,
            },
            &policy,
            physical,
            promotion.clone(),
            parcels,
        )
        .await?;
        let result = (priced.tax_cents, priced.shipping_cents);
        delivery = Some(priced);
        result
    } else {
        let policy = checkout::collection_policy(tx).await?;
        let (tax, _) = checkout::collection_tax(net_physical, &policy)?;
        collection = Some(policy);
        (tax, 0)
    };
    let subtotal = checked(
        i128::from(net_physical)
            + digital
                .iter()
                .map(|d| i128::from(d.total_cents - d.tax_cents))
                .sum::<i128>(),
    )?;
    let tax = checked(
        i128::from(physical_tax)
            + digital
                .iter()
                .map(|d| i128::from(d.tax_cents))
                .sum::<i128>(),
    )?;
    let total = checked(i128::from(subtotal) + i128::from(tax) + i128::from(shipping_cents))?;
    let version = super::version(
        &(
            choice,
            cart.as_slice(),
            terms,
            digital.as_slice(),
            &promotion,
            &service_promotion,
            &policy,
            &delivery,
            &collection,
        ),
        &(subtotal, tax, total),
    )?;
    Ok(Review {
        cart,
        quotes,
        digital,
        promotion,
        service_promotion,
        delivery,
        collection,
        policy,
        subtotal,
        tax,
        total,
        version,
    })
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut choice): Json<Choice>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let draft = review(&mut tx, user, &mut choice, false).await?;
    tx.commit().await?;
    if let Some(delivery) = draft
        .delivery
        .as_ref()
        .filter(|_| draft.policy.stripe_tax_check)
    {
        check_provider_tax(&db, user, &draft.policy, delivery, &draft.version).await?;
    }
    let mut methods = Vec::new();
    if draft.total > 0 {
        methods.push(draft.manual_method());
        if draft.stripe_has_payable_amount_and_hold() && payments::available(&db).await? {
            methods.push(PaymentMethod::Stripe);
        }
    }
    Ok(private(
        json!({"payment_methods":methods,"stripe_livemode":payments::stripe_livemode(),"subtotal_cents":draft.subtotal,"tax_cents":draft.tax,
        "shipping_cents":draft.shipping(),"total_cents":draft.total,"quote_version":draft.version}),
    ))
}

async fn tax_evidence(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    draft: &Review,
) -> Result<i64> {
    let lines: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT id,quantity*unit_cents FROM commerce_order_lines
        WHERE order_id=$1 AND origin<>'studio_digital' ORDER BY id",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    let rules = draft.tax_rules();
    let mut taxable = 0_i128;
    let mut total_tax = 0_i64;
    for (id, amount) in lines {
        let start = taxable;
        taxable += i128::from(amount);
        let components: Vec<Value> = rules
            .iter()
            .map(|(name, rate)| {
                let rate128 = i128::from(*rate);
                let tax =
                    ((taxable * rate128 + 5000) / 10000 - (start * rate128 + 5000) / 10000) as i64;
                total_tax += tax;
                json!({"name":name,"basis_points":rate,"taxable_cents":amount,"amount_cents":tax})
            })
            .collect();
        sqlx::query("UPDATE commerce_order_lines SET checkout_tax_evidence=$2 WHERE id=$1")
            .bind(id)
            .bind(json!(components))
            .execute(&mut **tx)
            .await?;
    }
    Ok(total_tax)
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let submitted_version = match input.payment_method {
        Some(method) => super::version(&input.quote_version, &method)?,
        None => input.quote_version.clone(),
    };
    let previous: Option<(Uuid,Option<String>)> = sqlx::query_as(
        "SELECT id,unified_checkout_version FROM commerce_orders WHERE user_id=$1 AND checkout_key=$2")
        .bind(user).bind(input.key).fetch_optional(&mut *tx).await?;
    if let Some((order, version)) = previous {
        return if version.as_deref() == Some(&submitted_version) {
            Ok(private(json!({"id":order})))
        } else {
            Err(CONFLICT)
        };
    }
    let mut draft = review(&mut tx, user, &mut input.choice, true).await?;
    if draft.version != input.quote_version {
        return Err(CONFLICT);
    }
    let mut delivery_snapshot = draft.delivery.as_ref().map(|delivery| json!(delivery));
    if draft.delivery.is_some() && draft.policy.stripe_tax_check {
        let id: String = sqlx::query_scalar(
            "SELECT provider_calculation FROM delivery_tax_checks
            WHERE user_id=$1 AND quote_version=$2 AND expires_at>now()",
        )
        .bind(user)
        .bind(&draft.version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(CONFLICT)?;
        if let Some(snapshot) = &mut delivery_snapshot {
            snapshot["stripe_tax_calculation"] = json!(id);
        }
    }
    let selected = input
        .payment_method
        .unwrap_or_else(|| draft.manual_method());
    let method = match selected {
        PaymentMethod::Stripe if draft.stripe_has_payable_amount_and_hold() => {
            if !payments::configured()
                || !sqlx::query_scalar::<_, bool>(
                    "SELECT stripe_enabled FROM payment_settings FOR SHARE",
                )
                .fetch_one(&mut *tx)
                .await?
            {
                return Err(CONFLICT);
            }
            "stripe"
        }
        PaymentMethod::CashOnCollection if selected == draft.manual_method() => {
            "cash_on_collection"
        }
        PaymentMethod::BankTransfer if selected == draft.manual_method() => "bank_transfer",
        _ => return Err(CONFLICT),
    };
    let (channel, revision, location, instructions) = if let Some(collection) = &draft.collection {
        (
            "collection",
            collection.revision,
            collection.location.as_str(),
            collection.instructions.as_str(),
        )
    } else {
        (
            "shipping",
            draft.policy.revision,
            "",
            draft.policy.transfer_instructions.as_str(),
        )
    };
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
            subtotal_cents,tax_cents,total_cents,shipping_cents,delivery_snapshot,policy_revision,tax_basis_points,location,instructions,expires_at,unified_checkout_version)
        VALUES($1,$2,$3,$4,$5,'CAD',$6,$7,$8,$9,$10,$11,$12,$13,$14,now()+make_interval(hours=>$15),$16)")
        .bind(order).bind(user).bind(input.key).bind(method).bind(channel)
        .bind(draft.subtotal).bind(draft.tax).bind(draft.total).bind(draft.shipping()).bind(delivery_snapshot)
        .bind(revision).bind(draft.collection.as_ref().map_or(0,|p|p.tax_basis_points))
        .bind(location).bind(instructions).bind(draft.hold_hours()).bind(&submitted_version).execute(&mut *tx).await?;
    if input.choice.include_cart {
        promotions::record(&mut tx, user, order, draft.promotion.as_ref()).await?;
        checkout::store_lines(
            &mut tx,
            user,
            order,
            promotions::priced_lines(std::mem::take(&mut draft.cart), draft.promotion.as_ref()),
        )
        .await?;
    }
    for (quote, subtotal) in std::mem::take(&mut draft.quotes) {
        quote.store(&mut tx, order, subtotal).await?;
    }
    promotions::record_redemption(&mut tx, user, order, draft.service_promotion.as_ref()).await?;
    let physical_tax = tax_evidence(&mut tx, order, &draft).await?;
    let mut digital_tax = 0_i64;
    for license in &draft.digital {
        if digital_sales::previous_purchase(&mut tx, user, license)
            .await?
            .is_some()
        {
            return Err(CONFLICT);
        }
        let line = digital_sales::store_line(&mut tx, order, license).await?;
        digital_tax += license.tax_cents;
        sqlx::query("UPDATE commerce_order_lines SET checkout_tax_evidence=$2 WHERE id=$1")
            .bind(line).bind(json!([{"name":"Digital sales tax","basis_points":license.tax_basis_points,
                "taxable_cents":license.total_cents-license.tax_cents,"amount_cents":license.tax_cents}]))
            .execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE commerce_orders SET checkout_tax_evidence=$2 WHERE id=$1")
        .bind(order)
        .bind(
            json!({"physical_lines_tax_cents":physical_tax,"digital_lines_tax_cents":digital_tax,
            "shipping_tax_cents":draft.tax-physical_tax-digital_tax}),
        )
        .execute(&mut *tx)
        .await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    if draft.total == 0 {
        orders::set_status(&mut tx, order, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(private(json!({"id":order})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/checkout/unified/review", post(preview))
        .route("/api/checkout/unified/confirm", post(confirm))
}

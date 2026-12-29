use super::*;
use axum::extract::Query;
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

mod configuration;
mod tax_controls;
mod quoted;
pub(super) mod tracking;
mod unified;

pub(super) const MISSING: Error = Error(StatusCode::NOT_FOUND, "Delivery record unavailable");
pub(super) const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "Delivery requires a new review or staff assistance",
);

#[derive(FromRow, Serialize, Deserialize)]
struct Policy {
    enabled: bool,
    #[serde(default)]
    revision: i64,
    transfer_instructions: String,
    hold_hours: i32,
    #[serde(default)]
    stripe_tax_check: bool,
    stripe_product_tax_code: Option<String>,
    stripe_shipping_tax_code: Option<String>,
}

#[derive(FromRow, Serialize, Deserialize)]
struct Zone {
    province: String,
    postal_prefix: String,
    enabled: bool,
    name: String,
    carrier: String,
    base_cents: i64,
    per_kg_cents: i64,
    free_from_cents: Option<i64>,
    tare_g: i32,
    max_gross_g: i32,
    length_mm: i32,
    width_mm: i32,
    height_mm: i32,
    padding_mm: i32,
    dim_divisor: i32,
}

#[derive(FromRow, Serialize, Deserialize)]
struct TaxRule {
    province: String,
    gst_bps: i32,
    hst_bps: i32,
    pst_bps: i32,
    qst_bps: i32,
    gst_shipping: bool,
    hst_shipping: bool,
    pst_shipping: bool,
    qst_shipping: bool,
}

#[derive(Serialize)]
struct Tax {
    name: &'static str,
    basis_points: i32,
    taxable_cents: i64,
    amount_cents: i64,
}

#[derive(Serialize)]
struct Package {
    quantity: i32,
    dimensions_mm: [i32; 3],
    net_g: i64,
    gross_g: i64,
    billable_g: i64,
    unit_shipping_cents: i64,
}

#[derive(Deserialize)]
struct Selection {
    shipping: Uuid,
    billing: Option<Uuid>,
    customization: Option<Uuid>,
    manufacturing: Option<Uuid>,
    promo_code: Option<String>,
    #[serde(default)]
    include_cart: bool,
}

#[derive(Deserialize)]
struct Confirmation {
    key: Uuid,
    quote_version: String,
    #[serde(flatten)]
    selection: Selection,
}

#[derive(FromRow)]
struct PreviousOrder {
    id: Uuid,
    delivery_method: String,
    catalog_request_id: Option<Uuid>,
    studio_quote_id: Option<Uuid>,
    quote_with_cart: bool,
    unified_checkout_version: Option<String>,
}

#[derive(Serialize)]
struct DeliveryQuote {
    revision: i64,
    subtotal_cents: i64,
    promotion: Option<promotions::Applied>,
    shipping_cents: i64,
    tax_cents: i64,
    total_cents: i64,
    taxes: Vec<Tax>,
    tax_exemption_ids: Vec<Uuid>,
    packages: Vec<Package>,
    zone_name: String,
    carrier: String,
    shipping_address: addresses::Address,
    billing_address: addresses::Address,
    currency: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    quote_with_cart: bool,
}

#[derive(Deserialize)]
struct ItemSize {
    length_mm: Option<i64>,
    height_mm: i64,
    width_mm: i64,
    depth_mm: i64,
    weight_g: i64,
}

pub(super) fn decode(raw: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read delivery record",
        )
    })
}

pub(super) fn private(value: Value) -> Response {
    ([("cache-control", "private, no-store")], Json(value)).into_response()
}

fn checked(value: i128) -> Result<i64> {
    i64::try_from(value).map_err(|_| CONFLICT)
}

fn packaging(zone: &Zone, size: ItemSize, quantity: i32) -> Result<Package> {
    let mut dimensions = [
        size.length_mm.unwrap_or(size.depth_mm),
        size.width_mm,
        size.height_mm,
    ];
    let parcel = [zone.length_mm, zone.width_mm, zone.height_mm];
    let mut inside = parcel.map(|d| i64::from(d - 2 * zone.padding_mm));
    dimensions.sort_unstable();
    inside.sort_unstable();
    let gross = size
        .weight_g
        .checked_add(i64::from(zone.tare_g))
        .ok_or(CONFLICT)?;
    if dimensions
        .into_iter()
        .zip(inside)
        .any(|(item, box_side)| item < 1 || item > box_side)
        || size.weight_g < 1
        || gross > i64::from(zone.max_gross_g)
    {
        return Err(CONFLICT);
    }
    // A divisor in cm³/kg divides mm³ directly to give dimensional grams.
    let volume: i64 = parcel.into_iter().map(i64::from).product();
    let dimensional = if zone.dim_divisor == 0 {
        0
    } else {
        let divisor = i64::from(zone.dim_divisor);
        (volume + divisor - 1) / divisor
    };
    let billable_g = gross.max(dimensional);
    let grams = i128::from(billable_g);
    let fee = i128::from(zone.base_cents) + (grams * i128::from(zone.per_kg_cents) + 999) / 1000;
    Ok(Package {
        quantity,
        dimensions_mm: parcel,
        net_g: size.weight_g,
        gross_g: gross,
        billable_g,
        unit_shipping_cents: checked(fee)?,
    })
}

fn destination_tax(rule: &TaxRule, subtotal: i64, freight: i64) -> Result<Vec<Tax>> {
    [
        ("GST", rule.gst_bps, rule.gst_shipping),
        ("HST", rule.hst_bps, rule.hst_shipping),
        ("PST", rule.pst_bps, rule.pst_shipping),
        ("QST", rule.qst_bps, rule.qst_shipping),
    ]
    .into_iter()
    .filter(|(_, bps, _)| *bps > 0)
    .map(|(name, basis_points, shipping)| {
        let taxable_cents = subtotal
            .checked_add(if shipping { freight } else { 0 })
            .ok_or(CONFLICT)?;
        let amount_cents =
            checked((i128::from(taxable_cents) * i128::from(basis_points) + 5000) / 10000)?;
        Ok(Tax {
            name,
            basis_points,
            taxable_cents,
            amount_cents,
        })
    })
    .collect()
}

async fn policy(tx: &mut Transaction<'_, Postgres>) -> Result<Policy> {
    Ok(sqlx::query_as(
        "SELECT enabled,revision,transfer_instructions,hold_hours,
         stripe_tax_check,stripe_product_tax_code,stripe_shipping_tax_code FROM delivery_policy FOR SHARE",
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn quote(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    choice: Selection,
    policy: &Policy,
    items: &[checkout::Offer],
    reserve: bool,
) -> Result<DeliveryQuote> {
    let merchandise = checkout::subtotal(items)?;
    let promotion = promotions::review(tx, user, items, true, reserve).await?;
    calculate(
        tx,
        user,
        choice,
        policy,
        merchandise,
        promotion,
        cart_parcels(items)?,
    )
    .await
}

fn cart_parcels(items: &[checkout::Offer]) -> Result<Vec<(ItemSize, i32)>> {
    items
        .iter()
        .map(|item| {
            let spec = item.specification.as_deref().ok_or(CONFLICT)?;
            Ok((
                serde_json::from_str(spec).map_err(|_| CONFLICT)?,
                item.quantity,
            ))
        })
        .collect()
}

async fn calculate(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    choice: Selection,
    policy: &Policy,
    merchandise: i64,
    promotion: Option<promotions::Applied>,
    parcels: Vec<(ItemSize, i32)>,
) -> Result<DeliveryQuote> {
    if !policy.enabled {
        return Err(CONFLICT);
    }
    let shipping = addresses::address(tx, user, choice.shipping).await?;
    let billing = match choice.billing {
        Some(id) if id != choice.shipping => addresses::address(tx, user, id).await?,
        _ => shipping.clone(),
    };
    let fsa = shipping.postal_code.get(..3).ok_or(CONFLICT)?;
    let zone:Zone=sqlx::query_as("SELECT id,province::text,postal_prefix,enabled,name,carrier,base_cents,
            per_kg_cents,free_from_cents,tare_g,max_gross_g,length_mm,width_mm,height_mm,padding_mm,dim_divisor
        FROM delivery_zones WHERE province=$1::ca_province AND postal_prefix IN ('',$2)
        ORDER BY length(postal_prefix) DESC LIMIT 1")
        .bind(&shipping.province).bind(fsa).fetch_optional(&mut **tx).await?
        .filter(|z:&Zone|z.enabled).ok_or(CONFLICT)?;
    let rule:TaxRule=sqlx::query_as("SELECT province::text,gst_bps,hst_bps,pst_bps,qst_bps,
        gst_shipping,hst_shipping,pst_shipping,qst_shipping FROM delivery_tax_rules WHERE province=$1::ca_province")
        .bind(&shipping.province).fetch_optional(&mut **tx).await?
        .ok_or(Error(StatusCode::CONFLICT,"Delivery tax rules have not been reviewed for this destination"))?;
    let subtotal = merchandise - promotion.as_ref().map_or(0, |p| p.discount_cents);
    let packages = parcels
        .into_iter()
        .map(|(size, quantity)| packaging(&zone, size, quantity))
        .collect::<Result<Vec<_>>>()?;
    let freight = if promotion.as_ref().is_some_and(|p| p.free_shipping)
        || zone.free_from_cents.is_some_and(|floor| subtotal >= floor)
    {
        0
    } else {
        checked(
            packages
                .iter()
                .map(|p| i128::from(p.quantity) * i128::from(p.unit_shipping_cents))
                .sum(),
        )?
    };
    let mut taxes = destination_tax(&rule, subtotal, freight)?;
    let tax_exemption_ids = tax_controls::apply(tx, user, &shipping.province, &mut taxes).await?;
    let tax_cents = checked(taxes.iter().map(|t| i128::from(t.amount_cents)).sum())?;
    let total_cents = checked(i128::from(subtotal) + i128::from(freight) + i128::from(tax_cents))?;
    Ok(DeliveryQuote {
        revision: policy.revision,
        subtotal_cents: subtotal,
        promotion,
        shipping_cents: freight,
        tax_cents,
        total_cents,
        taxes,
        tax_exemption_ids,
        packages,
        zone_name: zone.name,
        carrier: zone.carrier,
        shipping_address: shipping,
        billing_address: billing,
        currency: "CAD",
        quote_with_cart: choice.include_cart,
    })
}

fn version(items: &(impl Serialize + ?Sized), quote: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(&(items, quote)).map_err(|_| CONFLICT)?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(selection): Query<Selection>,
) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let policy = policy(&mut tx).await?;
    let lines = quoted::Lines::load(&mut tx, user, &selection, false).await?;
    let (quote, version) = lines
        .review(&mut tx, user, selection, &policy, false)
        .await?;
    tx.commit().await?;
    if policy.stripe_tax_check {
        check_provider_tax(&db, user, &policy, &quote, &version).await?;
    }
    Ok(private(json!({"quote":quote,"quote_version":version})))
}

async fn check_provider_tax(
    db: &PgPool,
    user: Uuid,
    policy: &Policy,
    quote: &DeliveryQuote,
    version: &str,
) -> Result<()> {
    let cached: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM delivery_tax_checks WHERE user_id=$1
        AND quote_version=$2 AND expires_at>now())",
    )
    .bind(user)
    .bind(version)
    .fetch_one(db)
    .await?;
    if cached {
        return Ok(());
    }
    let attempts:i32=sqlx::query_scalar("INSERT INTO delivery_tax_rate_limits(user_id,bucket)
        VALUES($1,date_bin(interval '5 minutes',now(),timestamptz '2020-01-01 00:00:00+00'))
        ON CONFLICT(user_id,bucket) DO UPDATE SET attempts=delivery_tax_rate_limits.attempts+1 RETURNING attempts")
        .bind(user).fetch_one(db).await?;
    if attempts > 6 {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Delivery tax was checked too often. Please try again shortly",
        ));
    }
    let check = payments::tax::check(payments::tax::Input {
        address: &quote.shipping_address,
        subtotal: quote.subtotal_cents,
        shipping: quote.shipping_cents,
        expected_tax: quote.tax_cents,
        expected_total: quote.total_cents,
        product_code: policy.stripe_product_tax_code.as_deref().ok_or(CONFLICT)?,
        shipping_code: policy.stripe_shipping_tax_code.as_deref().ok_or(CONFLICT)?,
    })
    .await?;
    sqlx::query("INSERT INTO delivery_tax_checks(user_id,quote_version,provider_calculation,expires_at)
        VALUES($1,$2,$3,least($4,now()+interval '15 minutes'))
        ON CONFLICT(user_id,quote_version) DO UPDATE SET provider_calculation=excluded.provider_calculation,expires_at=excluded.expires_at")
        .bind(user).bind(version).bind(check.provider_id).bind(check.expires_at).execute(db).await?;
    Ok(())
}

pub(super) async fn clear_expired_checks(db: &PgPool) -> Result<()> {
    sqlx::query("DELETE FROM delivery_tax_checks WHERE expires_at<=now()")
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM delivery_tax_rate_limits WHERE bucket<now()-interval '1 day'")
        .execute(db)
        .await?;
    Ok(())
}

async fn place(db: &PgPool, user: Uuid, request: Confirmation) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let custom = request.selection.customization;
    let studio = request.selection.manufacturing;
    if custom.is_some() && studio.is_some() {
        return Err(bad());
    }
    let previous: Option<PreviousOrder> = sqlx::query_as(
        "SELECT o.id,o.delivery_method,o.catalog_request_id,o.studio_quote_id,
                coalesce(o.delivery_snapshot->'quote_with_cart'='true'::jsonb,false) AS quote_with_cart,
                o.unified_checkout_version
          FROM commerce_orders o
          WHERE o.user_id=$1 AND (o.checkout_key=$2 OR EXISTS (
              SELECT 1 FROM commerce_quote_purchases p WHERE p.order_id=o.id
              AND (p.catalog_request_id=$3 OR p.studio_quote_id=$4)))
          ORDER BY (o.checkout_key=$2) DESC LIMIT 1",
    )
    .bind(user)
    .bind(request.key)
    .bind(custom)
    .bind(studio)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing) = previous {
        return if existing.delivery_method == "shipping"
            && existing.unified_checkout_version.is_none()
            && custom == existing.catalog_request_id
            && studio == existing.studio_quote_id
            && existing.quote_with_cart == request.selection.include_cart
        {
            Ok(existing.id)
        } else {
            Err(CONFLICT)
        };
    }
    let policy = policy(&mut tx).await?;
    let lines = quoted::Lines::load(&mut tx, user, &request.selection, true).await?;
    let (quote, version) = lines
        .review(&mut tx, user, request.selection, &policy, true)
        .await?;
    if version != request.quote_version {
        return Err(CONFLICT);
    }
    let mut snapshot = serde_json::to_value(&quote).map_err(|_| CONFLICT)?;
    if policy.stripe_tax_check {
        let id: Option<String> = sqlx::query_scalar(
            "SELECT provider_calculation FROM delivery_tax_checks
            WHERE user_id=$1 AND quote_version=$2 AND expires_at>now()",
        )
        .bind(user)
        .bind(&request.quote_version)
        .fetch_optional(&mut *tx)
        .await?;
        snapshot["stripe_tax_calculation"] = json!(id.ok_or(CONFLICT)?);
    }
    let snapshot = snapshot.to_string();
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
            subtotal_cents,tax_cents,total_cents,shipping_cents,delivery_snapshot,policy_revision,tax_basis_points,location,instructions,expires_at,catalog_request_id,studio_quote_id)
        VALUES($1,$2,$3,'bank_transfer','shipping','CAD',$4,$5,$6,$7,$8::jsonb,$9,0,'',$10,now()+make_interval(hours=>$11),$12,$13)")
        .bind(order).bind(user).bind(request.key).bind(quote.subtotal_cents).bind(quote.tax_cents).bind(quote.total_cents)
        .bind(quote.shipping_cents).bind(snapshot).bind(quote.revision).bind(policy.transfer_instructions).bind(policy.hold_hours).bind(custom).bind(studio)
        .execute(&mut *tx).await?;
    lines.store(&mut tx, user, order, &quote).await?;
    let rates = quote.taxes.iter().map(|tax| (tax.name, tax.basis_points)).collect::<Vec<_>>();
    record_physical_tax(&mut tx, order, &rates, quote.tax_cents).await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    if (custom.is_some() || studio.is_some()) && quote.total_cents == 0 {
        orders::set_status(&mut tx, order, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(order)
}

pub(super) async fn allocate_line_tax(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    rules: &[(&str, i32)],
) -> Result<i64> {
    let lines: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT id,quantity*unit_cents FROM commerce_order_lines
        WHERE order_id=$1 AND origin<>'studio_digital' ORDER BY id",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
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

pub(super) async fn record_physical_tax(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    rules: &[(&str, i32)],
    total_tax: i64,
) -> Result<()> {
    let physical_tax = allocate_line_tax(tx, order, rules).await?;
    let shipping_tax = total_tax.checked_sub(physical_tax).filter(|tax| *tax >= 0).ok_or(CONFLICT)?;
    sqlx::query("UPDATE commerce_orders SET checkout_tax_evidence=$2 WHERE id=$1")
        .bind(order)
        .bind(json!({"physical_lines_tax_cents":physical_tax,"digital_lines_tax_cents":0,
            "shipping_tax_cents":shipping_tax}))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(request): Json<Confirmation>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    Ok(private(json!({"id":place(&db,user,request).await?})))
}

async fn available(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    customer(&db, &h).await?;
    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM delivery_policy")
        .fetch_one(&db)
        .await?;
    Ok(private(json!({"enabled":enabled})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/checkout/delivery", get(available))
        .route("/api/checkout/delivery/quote", get(preview).post(confirm))
        .merge(unified::routes())
        .merge(configuration::routes())
        .merge(tax_controls::routes())
        .merge(tracking::routes())
}

#[cfg(test)]
mod tests;

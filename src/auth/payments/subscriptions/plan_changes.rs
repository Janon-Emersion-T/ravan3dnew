use super::*;

const STALE: Error = Error(
    StatusCode::CONFLICT,
    "The subscription or price changed. Review a new preview.",
);
const BUSY: Error = Error(
    StatusCode::CONFLICT,
    "A subscription change already needs payment or reconciliation.",
);
const PENDING: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "Waiting for Stripe to identify the plan-change invoice.",
);

#[derive(FromRow)]
struct Quote {
    id: Uuid,
    subscription_id: Uuid,
    from_price: String,
    to_tier: Uuid,
    to_price: String,
    to_cents: i32,
    to_interval: String,
    item_id: String,
    base_invoice: String,
    starts_at: DateTime<Utc>,
    preview_total: i32,
    preview_due: i32,
    status: String,
}

#[derive(FromRow)]
struct Plan {
    stripe_price_id: String,
    subscription_cents: i32,
    billing_interval: String,
}

pub(super) async fn verify_price(
    stripe: &stripe::Stripe,
    price: &str,
    cents: i32,
    interval: &str,
    require_exclusive_tax: bool,
) -> Result<bool> {
    if !price_id(price) {
        return Err(GATEWAY);
    }
    let value: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/prices/{price}"))?).await?;
    Ok(value["id"] == price
        && value["active"] == true
        && value["livemode"] == stripe::livemode()
        && value["currency"] == "cad"
        && value["unit_amount"] == cents
        && (!require_exclusive_tax || value["tax_behavior"] == "exclusive")
        && value["billing_scheme"] == "per_unit"
        && value["recurring"]["interval"] == interval
        && value["recurring"]["interval_count"] == 1
        && value["recurring"]["usage_type"] == "licensed")
}

pub(super) fn max_period(interval: &str) -> chrono::Duration {
    chrono::Duration::days(if interval == "year" { 367 } else { 32 })
}

fn cents(value: &Value, path: &str) -> Result<i32> {
    value
        .pointer(path)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or(GATEWAY)
}

async fn current(db: &PgPool, user: Uuid) -> Result<Enrollment> {
    sqlx::query_as("SELECT * FROM membership_subscriptions
        WHERE user_id=$1 AND ended_at IS NULL AND stripe_subscription IS NOT NULL
        AND EXISTS(SELECT 1 FROM membership_subscription_invoices i
                   WHERE i.subscription_id=membership_subscriptions.id AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL)")
        .bind(user).fetch_optional(db).await?.ok_or(UNAVAILABLE)
}

async fn remote_current(stripe: &stripe::Stripe, record: &Enrollment) -> Result<(String, String)> {
    let remote = record
        .stripe_subscription
        .as_deref()
        .filter(|v| provider_id(v, "sub_"))
        .ok_or(GATEWAY)?;
    let state: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/subscriptions/{remote}"))?).await?;
    validate_subscription(record, string(&state, "/customer")?, string(&state, "/id")?)?;
    if state["livemode"] != stripe::livemode()
        || membership_id(&state, "/metadata/ravan_membership")? != Some(record.id)
        || state["status"] != "active"
        || state["collection_method"] != "charge_automatically"
        || state["cancel_at_period_end"] != false
        || !state["pending_update"].is_null()
        || state["items"]["has_more"] != false
    {
        return Err(BUSY);
    }
    let items = state["items"]["data"].as_array().ok_or(GATEWAY)?;
    let [item] = items.as_slice() else {
        return Err(UNAVAILABLE);
    };
    let id = string(item, "/id")?;
    let invoice = string(&state, "/latest_invoice")?;
    if !provider_id(id, "si_")
        || !provider_id(invoice, "in_")
        || item["price"]["id"] != record.price_id
        || item["quantity"] != 1
        || timestamp(item, "/current_period_end")? <= Utc::now() + chrono::Duration::minutes(5)
    {
        return Err(STALE);
    }
    Ok((id.to_owned(), invoice.to_owned()))
}

async fn remote_preview(
    stripe: &stripe::Stripe,
    subscription: &str,
    item: &str,
    price: &str,
    date: i64,
) -> Result<Value> {
    let date = date.to_string();
    let result: Value = stripe::decode(form(
        stripe.request(Method::POST, "/invoices/create_preview")?,
        &[
            ("subscription", subscription),
            ("subscription_details[items][0][id]", item),
            ("subscription_details[items][0][price]", price),
            ("subscription_details[items][0][quantity]", "1"),
            ("subscription_details[proration_behavior]", "always_invoice"),
            ("subscription_details[proration_date]", &date),
        ],
    )?)
    .await?;
    if result["livemode"] != stripe::livemode()
        || result["currency"] != "cad"
        || result
            .pointer("/parent/subscription_details/subscription")
            .and_then(Value::as_str)
            != Some(subscription)
        || result["lines"]["has_more"] != false
    {
        return Err(GATEWAY);
    }
    Ok(result)
}

fn preview_breakdown(invoice: &Value, target: &str) -> Result<i64> {
    let items = invoice["lines"]["data"].as_array().ok_or(GATEWAY)?;
    if !items
        .iter()
        .any(|line| line["pricing"]["price_details"]["price"] == target)
    {
        return Err(STALE);
    }
    items
        .iter()
        .filter(|line| line["parent"]["subscription_item_details"]["proration"] == true)
        .try_fold(0i64, |total, line| {
            Ok(total + i64::from(cents(line, "/amount")?))
        })
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(tier): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let record = current(&db, user).await?;
    let plan: Plan = sqlx::query_as(
        "SELECT stripe_price_id,subscription_cents,billing_interval FROM membership_tiers
        WHERE id=$1 AND enabled AND stripe_price_id IS NOT NULL",
    )
    .bind(tier)
    .fetch_optional(&db)
    .await?
    .ok_or(UNAVAILABLE)?;
    if record.tier_id == tier
        || record.price_id == plan.stripe_price_id
        || (record.unit_cents == plan.subscription_cents
            && record.billing_interval == plan.billing_interval)
        || !verify_price(
            &stripe,
            &plan.stripe_price_id,
            plan.subscription_cents,
            &plan.billing_interval,
            false,
        )
        .await?
    {
        return Err(UNAVAILABLE);
    }
    let (item, invoice) = remote_current(&stripe, &record).await?;
    let subscription = record.stripe_subscription.as_deref().ok_or(GATEWAY)?;
    let starts = Utc::now().timestamp();
    let receipt =
        remote_preview(&stripe, subscription, &item, &plan.stripe_price_id, starts).await?;
    let proration = preview_breakdown(&receipt, &plan.stripe_price_id)?;
    let (total, due) = (cents(&receipt, "/total")?, cents(&receipt, "/amount_due")?);
    let id = Uuid::new_v4();
    let mut tx = db.begin().await?;
    let active = lock(&mut tx, record.id).await?;
    if active.price_id != record.price_id || active.ended_at.is_some() {
        return Err(STALE);
    }
    sqlx::query(
        "DELETE FROM membership_plan_changes WHERE subscription_id=$1 AND status='previewed'",
    )
    .bind(record.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO membership_plan_changes(id,subscription_id,from_price,to_tier,to_price,to_cents,
        to_interval,item_id,base_invoice,starts_at,preview_total,preview_due)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,to_timestamp($10),$11,$12)")
        .bind(id).bind(record.id).bind(record.price_id).bind(tier).bind(plan.stripe_price_id)
        .bind(plan.subscription_cents).bind(&plan.billing_interval).bind(item).bind(invoice).bind(starts)
        .bind(total).bind(due).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(private(
        json!({"id":id,"interval":plan.billing_interval,"recurring_cents":plan.subscription_cents,
        "proration_cents":proration,"next_invoice_total_cents":total,"next_invoice_due_cents":due,
        "expires_at":starts+300}),
    ))
}

async fn confirm(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let record = current(&db, user).await?;
    let quote: Quote =
        sqlx::query_as("SELECT * FROM membership_plan_changes WHERE id=$1 AND subscription_id=$2")
            .bind(id)
            .bind(record.id)
            .fetch_optional(&db)
            .await?
            .ok_or(MISSING)?;
    if matches!(
        quote.status.as_str(),
        "pending" | "payment_failed" | "applied"
    ) {
        return Ok(private(json!({"status":quote.status})));
    }
    if quote.status == "previewed" {
        let (item, base) = remote_current(&stripe, &record).await?;
        if item != quote.item_id || base != quote.base_invoice {
            return Err(STALE);
        }
        let subscription = record.stripe_subscription.as_deref().ok_or(GATEWAY)?;
        let invoice = remote_preview(
            &stripe,
            subscription,
            &item,
            &quote.to_price,
            quote.starts_at.timestamp(),
        )
        .await?;
        preview_breakdown(&invoice, &quote.to_price)?;
        if cents(&invoice, "/total")? != quote.preview_total
            || cents(&invoice, "/amount_due")? != quote.preview_due
        {
            return Err(STALE);
        }
        let mut tx = db.begin().await?;
        let locked = lock(&mut tx, record.id).await?;
        if locked.ended_at.is_some()
            || locked.price_id != quote.from_price
            || locked.cancel_at_period_end
        {
            return Err(STALE);
        }
        let changed=sqlx::query("UPDATE membership_plan_changes q SET status='submitting'
            WHERE q.id=$1 AND q.status='previewed' AND q.starts_at>now()-interval '5 minutes'
              AND EXISTS (SELECT 1 FROM membership_tiers t WHERE t.id=q.to_tier AND t.enabled
               AND t.stripe_price_id=q.to_price AND t.subscription_cents=q.to_cents AND t.billing_interval=q.to_interval)
              AND NOT EXISTS(SELECT 1 FROM membership_plan_changes x WHERE x.subscription_id=q.subscription_id
               AND x.status IN ('submitting','pending','payment_failed'))")
            .bind(id).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(STALE);
        }
        tx.commit().await?;
    } else if quote.status != "submitting"
        || Utc::now() - quote.starts_at > chrono::Duration::hours(22)
    {
        return Err(BUSY);
    }
    let remote = record
        .stripe_subscription
        .as_deref()
        .filter(|v| provider_id(v, "sub_"))
        .ok_or(GATEWAY)?;
    let date = quote.starts_at.timestamp().to_string();
    let result: Value = stripe::decode(form(
        stripe
            .request(Method::POST, &format!("/subscriptions/{remote}"))?
            .header("Idempotency-Key", format!("ravan-plan-change-{}", quote.id)),
        &[
            ("payment_behavior", "pending_if_incomplete"),
            ("proration_behavior", "always_invoice"),
            ("proration_date", &date),
            ("items[0][id]", &quote.item_id),
            ("items[0][price]", &quote.to_price),
            ("items[0][quantity]", "1"),
        ],
    )?)
    .await?;
    validate_subscription(
        &record,
        string(&result, "/customer")?,
        string(&result, "/id")?,
    )?;
    if result["livemode"] != stripe::livemode()
        || membership_id(&result, "/metadata/ravan_membership")? != Some(record.id)
    {
        return Err(GATEWAY);
    }
    let invoice = string(&result, "/latest_invoice")?;
    if !provider_id(invoice, "in_") || invoice == quote.base_invoice {
        return Err(PENDING);
    }
    sqlx::query(
        "UPDATE membership_plan_changes SET status='pending',invoice_id=$2
        WHERE id=$1 AND status='submitting' AND invoice_id IS NULL",
    )
    .bind(id)
    .bind(invoice)
    .execute(&db)
    .await?;
    Ok(private(json!({"status":"pending"})))
}

pub(super) async fn apply_paid(
    tx: &mut Transaction<'_, Postgres>,
    record: &Enrollment,
    invoice: &Value,
    id: &str,
    subscription: &str,
) -> Result<bool> {
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM membership_subscription_invoices
        WHERE invoice_id=$1 AND subscription_id=$2)",
    )
    .bind(id)
    .bind(record.id)
    .fetch_one(&mut **tx)
    .await?
    {
        return Ok(true);
    }
    if invoice["billing_reason"] != "subscription_update" {
        return Ok(false);
    }
    let quote: Option<Quote> = sqlx::query_as(
        "SELECT * FROM membership_plan_changes
        WHERE subscription_id=$1 AND invoice_id=$2",
    )
    .bind(record.id)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(quote) = quote else {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM membership_plan_changes
            WHERE subscription_id=$1 AND status='submitting')",
        )
        .bind(record.id)
        .fetch_one(&mut **tx)
        .await?;
        return if waiting { Err(PENDING) } else { Ok(false) };
    };
    if quote.subscription_id != record.id
        || quote.from_price != record.price_id
        || record.ended_at.is_some()
        || !matches!(quote.status.as_str(), "pending" | "payment_failed")
    {
        return Ok(true);
    }
    let candidates = invoice["lines"]["data"].as_array().ok_or(GATEWAY)?;
    let mut matching = candidates.iter().filter(|line| {
        let detail = &line["parent"]["subscription_item_details"];
        detail["subscription"] == subscription
            && detail["subscription_item"] == quote.item_id
            && line["pricing"]["price_details"]["price"] == quote.to_price
            && line["currency"] == "cad"
            && line["quantity"] == 1
    });
    let target = matching.next().ok_or(GATEWAY)?;
    let start = timestamp(target, "/period/start")?;
    let end = timestamp(target, "/period/end")?;
    let paid = cents(invoice, "/amount_paid")?;
    if matching.next().is_some()
        || paid < 0
        || end <= start
        || end - start > max_period(&quote.to_interval)
        || start < quote.starts_at - chrono::Duration::seconds(60)
        || start > Utc::now() + chrono::Duration::seconds(60)
    {
        return Err(GATEWAY);
    }
    sqlx::query(
        "UPDATE membership_subscription_invoices SET replaced_at=$2
        WHERE subscription_id=$1 AND replaced_at IS NULL AND ends_at>$2",
    )
    .bind(record.id)
    .bind(start)
    .execute(&mut **tx)
    .await?;
    sqlx::query("INSERT INTO membership_subscription_invoices(invoice_id,subscription_id,starts_at,ends_at,paid_cents,billing_interval)
        VALUES($1,$2,$3,$4,$5,$6)")
        .bind(id).bind(record.id).bind(start).bind(end).bind(paid).bind(&quote.to_interval).execute(&mut **tx).await?;
    sqlx::query("UPDATE membership_subscriptions SET tier_id=$2,price_id=$3,unit_cents=$4,billing_interval=$5,
        failed_invoice=NULL WHERE id=$1")
        .bind(record.id).bind(quote.to_tier).bind(quote.to_price).bind(quote.to_cents).bind(quote.to_interval)
        .execute(&mut **tx).await?;
    sqlx::query("UPDATE membership_plan_changes SET status='applied' WHERE id=$1")
        .bind(quote.id)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

pub(super) async fn recover_binding(db: &PgPool, enrollment: Uuid, invoice: &Value) -> Result<()> {
    if invoice["billing_reason"] != "subscription_update" || invoice["lines"]["has_more"] != false {
        return Ok(());
    }
    let id = string(invoice, "/id")?;
    let created = timestamp(invoice, "/created")?;
    let lines = invoice["lines"]["data"].as_array().ok_or(GATEWAY)?;
    let pending: Option<Quote> = sqlx::query_as(
        "SELECT * FROM membership_plan_changes
        WHERE subscription_id=$1 AND status='submitting' AND invoice_id IS NULL",
    )
    .bind(enrollment)
    .fetch_optional(db)
    .await?;
    let Some(quote) = pending else {
        return Ok(());
    };
    if id == quote.base_invoice
        || created < quote.starts_at
        || !lines.iter().any(|line| {
            line["pricing"]["price_details"]["price"] == quote.to_price
                && line["parent"]["subscription_item_details"]["subscription_item"] == quote.item_id
        })
    {
        return Ok(());
    }
    sqlx::query(
        "UPDATE membership_plan_changes SET status='pending',invoice_id=$2
        WHERE id=$1 AND status='submitting' AND invoice_id IS NULL",
    )
    .bind(quote.id)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn record_failure(
    db: &PgPool,
    enrollment: Uuid,
    invoice: &Value,
    event: &str,
) -> Result<()> {
    let id = string(invoice, "/id")?;
    if !provider_id(id, "in_") || invoice["livemode"] != stripe::livemode() || invoice["currency"] != "cad" {
        return Err(GATEWAY);
    }
    let subscription = string(invoice, "/parent/subscription_details/subscription")?;
    let owner = string(invoice, "/customer")?;
    let mut tx = db.begin().await?;
    let record = lock(&mut tx, enrollment).await?;
    validate_subscription(&record, owner, subscription)?;
    if invoice["billing_reason"] == "subscription_update" {
        let status = if event == "invoice.voided" {
            "voided"
        } else {
            "payment_failed"
        };
        let changed = sqlx::query(
            "UPDATE membership_plan_changes SET status=$3
            WHERE subscription_id=$1 AND invoice_id=$2 AND status IN ('pending','payment_failed')",
        )
        .bind(enrollment)
        .bind(id)
        .bind(status)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() == 0 {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM membership_plan_changes
                WHERE subscription_id=$1 AND status='submitting')",
            )
            .bind(enrollment)
            .fetch_one(&mut *tx)
            .await?;
            if waiting {
                return Err(PENDING);
            }
        }
    } else if event == "invoice.payment_failed" {
        sqlx::query(
            "UPDATE membership_subscriptions SET failed_invoice=$2 WHERE id=$1 AND ended_at IS NULL
            AND NOT EXISTS(SELECT 1 FROM membership_subscription_invoices WHERE invoice_id=$2)",
        )
        .bind(enrollment)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn pay_invoice(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let row: Option<(Uuid,String,String,String)> = sqlx::query_as("SELECT s.id,s.stripe_customer,s.stripe_subscription,
        coalesce((SELECT c.invoice_id FROM membership_plan_changes c WHERE c.subscription_id=s.id
                  AND c.status='payment_failed'),s.failed_invoice)
        FROM membership_subscriptions s WHERE s.user_id=$1 AND s.ended_at IS NULL
         AND s.stripe_customer IS NOT NULL AND (s.failed_invoice IS NOT NULL OR EXISTS(
           SELECT 1 FROM membership_plan_changes c WHERE c.subscription_id=s.id AND c.status='payment_failed'))")
        .bind(user).fetch_optional(&db).await?;
    let (owner, customer, subscription, id) = row.ok_or(MISSING)?;
    if !provider_id(&id, "in_") {
        return Err(GATEWAY);
    }
    let invoice: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/invoices/{id}"))?).await?;
    if invoice["id"] != id
        || invoice["customer"] != customer
        || invoice["livemode"] != stripe::livemode()
        || invoice["currency"] != "cad"
        || invoice["status"] != "open"
        || string(&invoice, "/parent/subscription_details/subscription")? != subscription
        || membership_id(
            &invoice,
            "/parent/subscription_details/metadata/ravan_membership",
        )? != Some(owner)
    {
        return Err(STALE);
    }
    let raw = string(&invoice, "/hosted_invoice_url")?;
    let url = Url::parse(raw).map_err(|_| GATEWAY)?;
    if raw.len() > 4096
        || url.scheme() != "https"
        || url.host_str() != Some("invoice.stripe.com")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.path().starts_with("/i/")
    {
        return Err(GATEWAY);
    }
    Ok(private(json!({"url":raw})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/account/membership/plan-preview/{tier}", post(preview))
        .route("/api/account/membership/plan-change/{id}", post(confirm))
        .route("/api/account/membership/pay-invoice", post(pay_invoice))
}

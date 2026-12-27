use super::*;
use axum::extract::Path;
use reqwest::{Method, Url};

#[derive(FromRow)]
struct Enrollment {
    id: Uuid,
    tier_id: Uuid,
    price_id: String,
    unit_cents: i32,
    return_url: String,
    checkout_expires_at: DateTime<Utc>,
    checkout_session: Option<String>,
    stripe_subscription: Option<String>,
    stripe_customer: Option<String>,
    ended_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Cancellation {
    cancel_at_period_end: bool,
}

const UNAVAILABLE: Error = Error(
    StatusCode::CONFLICT,
    "This membership plan is unavailable or already in use",
);

pub(in crate::auth) fn price_id(value: &str) -> bool {
    provider_id(value, "price_")
}

fn provider_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|id| {
        !id.is_empty() && id.len() <= 120 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn string<'a>(data: &'a Value, path: &str) -> Result<&'a str> {
    data.pointer(path).and_then(Value::as_str).ok_or(GATEWAY)
}

fn membership_id(value: &Value, path: &str) -> Result<Option<Uuid>> {
    value
        .pointer(path)
        .map(|v| {
            v.as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or(GATEWAY)
        })
        .transpose()
}

fn timestamp(value: &Value, path: &str) -> Result<DateTime<Utc>> {
    value
        .pointer(path)
        .and_then(Value::as_i64)
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .ok_or(GATEWAY)
}

async fn enrollment(db: &PgPool, user: Uuid, tier: Uuid, app: &str) -> Result<Enrollment> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR NO KEY UPDATE")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE membership_subscriptions SET ended_at=now() WHERE user_id=$1 AND ended_at IS NULL
        AND NOT checkout_attempted AND stripe_subscription IS NULL AND checkout_expires_at<now()",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?;
    let active: Option<Enrollment> = sqlx::query_as(
        "SELECT * FROM membership_subscriptions WHERE user_id=$1 AND ended_at IS NULL",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(active) = active {
        if active.tier_id != tier || active.stripe_subscription.is_some() {
            return Err(UNAVAILABLE);
        }
        return Ok(active);
    }
    let expires = (Utc::now() + chrono::Duration::hours(1)).timestamp();
    let result = sqlx::query_as("INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,checkout_expires_at)
        SELECT $1,$2,id,stripe_price_id,subscription_cents,$4,to_timestamp($5) FROM membership_tiers
        WHERE id=$3 AND enabled AND stripe_price_id IS NOT NULL RETURNING *")
        .bind(Uuid::new_v4()).bind(user).bind(tier).bind(app).bind(expires).fetch_optional(&mut *tx).await?.ok_or(UNAVAILABLE)?;
    tx.commit().await?;
    Ok(result)
}

fn form(
    request: reqwest::RequestBuilder,
    fields: &[(&str, &str)],
) -> Result<reqwest::RequestBuilder> {
    let mut encoded = Url::parse("https://api.stripe.com").map_err(|_| GATEWAY)?;
    encoded
        .query_pairs_mut()
        .extend_pairs(fields.iter().copied());
    Ok(request
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encoded.query().unwrap_or_default().to_owned()))
}

async fn remote_checkout(
    db: &PgPool,
    gateway: &stripe::Stripe,
    enrollment: &Enrollment,
) -> Result<Value> {
    let path = "/checkout/sessions";
    if let Some(session) = enrollment.checkout_session.as_deref() {
        if !stripe::session_id(session) {
            return Err(GATEWAY);
        }
        return stripe::decode(gateway.request(Method::GET, &format!("{path}/{session}"))?).await;
    }
    if enrollment.checkout_expires_at <= Utc::now() + chrono::Duration::minutes(32) {
        return Err(UNAVAILABLE);
    }
    let price: Value =
        stripe::decode(gateway.request(Method::GET, &format!("/prices/{}", enrollment.price_id))?)
            .await?;
    if price["id"] != enrollment.price_id
        || price["active"] != true
        || price["livemode"] != false
        || price["currency"] != "cad"
        || price["unit_amount"] != enrollment.unit_cents
        || price["recurring"]["interval"] != "month"
        || price["recurring"]["interval_count"] != 1
        || price["recurring"]["usage_type"] != "licensed"
        || price["billing_scheme"] != "per_unit"
    {
        sqlx::query(
            "UPDATE membership_subscriptions SET ended_at=now() WHERE id=$1
            AND ended_at IS NULL AND NOT checkout_attempted AND stripe_subscription IS NULL",
        )
        .bind(enrollment.id)
        .execute(db)
        .await?;
        return Err(UNAVAILABLE);
    }
    let marked = sqlx::query(
        "UPDATE membership_subscriptions SET checkout_attempted=true
        WHERE id=$1 AND ended_at IS NULL AND stripe_subscription IS NULL",
    )
    .bind(enrollment.id)
    .execute(db)
    .await?;
    if marked.rows_affected() == 0 {
        return Err(UNAVAILABLE);
    }
    let app = format!("{}/account/membership/", enrollment.return_url);
    let id = enrollment.id.to_string();
    let expiry = enrollment.checkout_expires_at.timestamp().to_string();
    stripe::decode(form(
        gateway
            .request(Method::POST, path)?
            .header("Idempotency-Key", format!("ravan-membership-{id}")),
        &[
            ("mode", "subscription"),
            ("payment_method_types[0]", "card"),
            ("adaptive_pricing[enabled]", "false"),
            ("automatic_tax[enabled]", "true"),
            ("billing_address_collection", "required"),
            ("client_reference_id", &id),
            ("metadata[ravan_membership]", &id),
            ("subscription_data[metadata][ravan_membership]", &id),
            ("line_items[0][price]", &enrollment.price_id),
            ("line_items[0][quantity]", "1"),
            ("expires_at", &expiry),
            ("success_url", &app),
            ("cancel_url", &app),
        ],
    )?)
    .await
}

async fn start(State(db): State<PgPool>, h: HeaderMap, Path(tier): Path<Uuid>) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let app = std::env::var("APP_URL").map_err(|_| OFFLINE)?;
    let record = enrollment(&db, user, tier, app.trim_end_matches('/')).await?;
    let session = remote_checkout(&db, &stripe, &record).await?;
    record_checkout(&db, record.id, &session).await?;
    if session["status"] != "open" {
        return Ok(private(json!({"url":null})));
    }
    let id = string(&session, "/id")?;
    let raw = string(&session, "/url")?;
    let url = Url::parse(raw).map_err(|_| GATEWAY)?;
    if raw.len() > 4096
        || url.scheme() != "https"
        || url.host_str() != Some("checkout.stripe.com")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != format!("/c/pay/{id}")
    {
        return Err(GATEWAY);
    }
    Ok(private(json!({"url":raw})))
}

async fn record_checkout(db: &PgPool, id: Uuid, session: &Value) -> Result<()> {
    let remote = string(session, "/id")?;
    if !stripe::session_id(remote)
        || session["mode"] != "subscription"
        || session["livemode"] != false
        || session["client_reference_id"] != id.to_string()
        || !matches!(
            session["status"].as_str(),
            Some("open" | "complete" | "expired")
        )
    {
        return Err(GATEWAY);
    }
    let checkout_expiry = timestamp(session, "/expires_at")?;
    let expired = session["status"] == "expired";
    let affected = sqlx::query("UPDATE membership_subscriptions SET checkout_session=$2,
        ended_at=CASE WHEN $4 AND stripe_subscription IS NULL THEN coalesce(ended_at,now()) ELSE ended_at END
        WHERE id=$1 AND (checkout_session IS NULL OR checkout_session=$2) AND checkout_expires_at=$3")
        .bind(id).bind(remote).bind(checkout_expiry).bind(expired).execute(db).await?;
    if affected.rows_affected() == 0 {
        return Err(GATEWAY);
    }
    Ok(())
}

async fn lock(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<Enrollment> {
    sqlx::query_as("SELECT * FROM membership_subscriptions WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(MISSING)
}

fn validate_subscription(record: &Enrollment, customer: &str, subscription: &str) -> Result<()> {
    if !provider_id(customer, "cus_")
        || !provider_id(subscription, "sub_")
        || record
            .stripe_customer
            .as_deref()
            .is_some_and(|known| known != customer)
        || record
            .stripe_subscription
            .as_deref()
            .is_some_and(|known| known != subscription)
    {
        return Err(GATEWAY);
    }
    Ok(())
}

async fn invoice_paid(db: &PgPool, id: Uuid, invoice: &Value) -> Result<()> {
    let details = "/parent/subscription_details/subscription";
    let subscription = string(invoice, details)?;
    let customer = string(invoice, "/customer")?;
    let invoice_id = string(invoice, "/id")?;
    if !provider_id(invoice_id, "in_")
        || invoice["livemode"] != false
        || invoice["currency"] != "cad"
        || invoice["status"] != "paid"
        || invoice["lines"]["has_more"] != false
    {
        return Err(GATEWAY);
    }
    let mut tx = db.begin().await?;
    let record = lock(&mut tx, id).await?;
    validate_subscription(&record, customer, subscription)?;
    let lines = invoice["lines"]["data"].as_array().ok_or(GATEWAY)?;
    let mut eligible = lines.iter().filter(|line| {
        line["pricing"]["price_details"]["price"] == record.price_id
            && line["parent"]["subscription_item_details"]["proration"] == false
            && line["parent"]["subscription_item_details"]["subscription"] == subscription
            && line["quantity"] == 1
            && line["currency"] == "cad"
            && line["amount"] == record.unit_cents
    });
    let first = eligible.next().ok_or(GATEWAY)?;
    let start = timestamp(first, "/period/start")?;
    let end = timestamp(first, "/period/end")?;
    let paid = invoice["amount_paid"]
        .as_i64()
        .and_then(|amount| i32::try_from(amount).ok())
        .ok_or(GATEWAY)?;
    if eligible.next().is_some()
        || end <= start
        || end - start > chrono::Duration::days(32)
        || paid < record.unit_cents
    {
        return Err(GATEWAY);
    }
    if record.ended_at.is_some() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE membership_subscriptions SET stripe_subscription=$2,stripe_customer=$3 WHERE id=$1",
    )
    .bind(id)
    .bind(subscription)
    .bind(customer)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO membership_subscription_invoices(invoice_id,subscription_id,starts_at,ends_at,paid_cents)
        VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(invoice_id).bind(id).bind(start).bind(end).bind(paid).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

async fn update_status(db: &PgPool, id: Uuid, data: &Value, event_time: i64) -> Result<()> {
    let customer = string(data, "/customer")?;
    let subscription = string(data, "/id")?;
    let canceled = matches!(string(data, "/status")?, "canceled" | "incomplete_expired");
    let scheduled = data["cancel_at_period_end"].as_bool().ok_or(GATEWAY)?;
    if data["livemode"] != false {
        return Err(GATEWAY);
    }
    let mut tx = db.begin().await?;
    if canceled {
        studio::cost::policy_lock(&mut tx).await?;
    }
    let record = lock(&mut tx, id).await?;
    validate_subscription(&record, customer, subscription)?;
    if record.ended_at.is_some() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE membership_subscriptions SET stripe_subscription=$2,stripe_customer=$3,
        cancel_at_period_end=$4,updated_event=greatest(updated_event,$5),
        ended_at=CASE WHEN $6 THEN now() ELSE ended_at END
        WHERE id=$1 AND ($6 OR updated_event <= $5)",
    )
    .bind(id)
    .bind(subscription)
    .bind(customer)
    .bind(scheduled)
    .bind(event_time)
    .bind(canceled)
    .execute(&mut *tx)
    .await?;
    if canceled {
        sqlx::query("UPDATE studio_credit_grants g SET revoked_at=now()
            FROM membership_monthly_grants mg JOIN membership_subscription_invoices i ON i.invoice_id=mg.stripe_invoice
            WHERE i.subscription_id=$1 AND mg.grant_id=g.id AND g.revoked_at IS NULL")
            .bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn webhook(
    db: &PgPool,
    kind: &str,
    object: &Value,
    created: Option<i64>,
) -> Result<bool> {
    let metadata = match kind {
        "checkout.session.completed" | "checkout.session.expired" => "/metadata/ravan_membership",
        "invoice.paid" => "/parent/subscription_details/metadata/ravan_membership",
        "customer.subscription.updated"
        | "customer.subscription.deleted"
        | "customer.subscription.created" => "/metadata/ravan_membership",
        _ => return Ok(false),
    };
    let Some(id) = membership_id(object, metadata)? else {
        return Ok(false);
    };
    match kind {
        "invoice.paid" => invoice_paid(db, id, object).await?,
        "checkout.session.completed" | "checkout.session.expired" => {
            record_checkout(db, id, object).await?
        }
        _ => {
            update_status(
                db,
                id,
                object,
                created.filter(|value| *value > 0).ok_or_else(bad)?,
            )
            .await?
        }
    }
    Ok(true)
}

async fn account(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let payload: String = sqlx::query_scalar("SELECT jsonb_build_object('plans',
        (SELECT coalesce(jsonb_agg(jsonb_build_object('id',id,'name',name,'subscription_cents',subscription_cents)
            ORDER BY priority DESC,name),'[]') FROM membership_tiers WHERE enabled AND stripe_price_id IS NOT NULL),
        'subscription',(SELECT jsonb_build_object('tier',t.name,'id',t.id,'cancel_at_period_end',s.cancel_at_period_end,
            'confirmed',s.stripe_subscription IS NOT NULL,'paid_through',(SELECT max(ends_at)
                FROM membership_subscription_invoices WHERE subscription_id=s.id))
            FROM membership_subscriptions s JOIN membership_tiers t ON t.id=s.tier_id WHERE s.user_id=$1 AND ended_at IS NULL)
        )::text").bind(user).fetch_one(&db).await?;
    let mut payload = delivery::decode(&payload)?;
    payload["checkout_available"] = json!(available(&db).await?);
    Ok(private(payload))
}

async fn cancel(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Cancellation>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let record: Enrollment = sqlx::query_as(
        "SELECT * FROM membership_subscriptions
        WHERE user_id=$1 AND ended_at IS NULL AND stripe_subscription IS NOT NULL",
    )
    .bind(user)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    let remote = record
        .stripe_subscription
        .as_deref()
        .filter(|id| provider_id(id, "sub_"))
        .ok_or(GATEWAY)?;
    let scheduled = if input.cancel_at_period_end {
        "true"
    } else {
        "false"
    };
    let state: Value = stripe::decode(form(
        stripe.request(Method::POST, &format!("/subscriptions/{remote}"))?,
        &[("cancel_at_period_end", scheduled)],
    )?)
    .await?;
    if state["id"] != remote
        || membership_id(&state, "/metadata/ravan_membership")? != Some(record.id)
    {
        return Err(GATEWAY);
    }
    update_status(&db, record.id, &state, Utc::now().timestamp()).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/account/membership/subscription",
            get(account).post(cancel),
        )
        .route("/api/account/membership/subscription/{tier}", post(start))
}

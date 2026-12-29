use super::*;
use axum::extract::Path;
use reqwest::{Method, Url};

pub(super) mod billing;
mod invoice_documents;
mod plan_changes;
mod purchase_promotions;

#[derive(FromRow)]
struct Enrollment {
    id: Uuid,
    tier_id: Uuid,
    price_id: String,
    unit_cents: i32,
    billing_interval: String,
    return_url: String,
    checkout_expires_at: DateTime<Utc>,
    checkout_session: Option<String>,
    stripe_subscription: Option<String>,
    stripe_customer: Option<String>,
    ended_at: Option<DateTime<Utc>>,
    cancel_at_period_end: bool,
    purchase_promotion_codes: Option<String>,
    purchase_promotion_version: Option<String>,
    purchase_discount_cents: i32,
    purchase_promotion_invoice: Option<String>,
}

#[derive(Deserialize)]
struct Reconciliation {
    checkout_session: Option<String>,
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

async fn enrollment(
    db: &PgPool,
    user: Uuid,
    tier: Uuid,
    app: &str,
    choice: &purchase_promotions::Choice,
) -> Result<Enrollment> {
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
        purchase_promotions::ensure_review(&active, choice)?;
        return Ok(active);
    }
    let tier_plan = purchase_promotions::plan(&mut tx, tier).await?;
    let promo = purchase_promotions::review(
        &mut tx,
        user,
        tier_plan.unit_cents,
        tier_plan.price_floor_cents,
        choice,
        true,
    )
    .await?;
    let discount =
        i32::try_from(promo.as_ref().map_or(0, |promo| promo.discount_cents)).map_err(|_| bad())?;
    let expires = (Utc::now() + chrono::Duration::hours(1)).timestamp();
    let identity = Uuid::new_v4();
    let result = sqlx::query_as(
        "INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,
            checkout_expires_at,billing_interval,purchase_promotion_codes,purchase_promotion_version,purchase_discount_cents)
         VALUES($1,$2,$3,$4,$5,$6,to_timestamp($7),$8,$9,$10,$11) RETURNING *",
    )
    .bind(identity).bind(user).bind(tier).bind(tier_plan.price_id).bind(tier_plan.unit_cents)
    .bind(app).bind(expires).bind(tier_plan.billing_interval).bind(promo.as_ref().map(|promo| &promo.code))
    .bind(promotions::version(promo.as_ref())?).bind(discount).fetch_one(&mut *tx).await?;
    promotions::record_membership(&mut tx, user, identity, promo.as_ref()).await?;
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
    if !plan_changes::verify_price(
        gateway,
        &enrollment.price_id,
        enrollment.unit_cents,
        &enrollment.billing_interval,
        enrollment.purchase_promotion_version.is_some(),
    )
    .await?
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
    let coupon = purchase_promotions::coupon(gateway, enrollment).await?;
    let mut fields = vec![
        ("mode", "subscription"),
        ("payment_method_collection", "always"),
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
    ];
    if let Some(coupon) = coupon.as_deref() {
        fields.push(("discounts[0][coupon]", coupon));
    }
    stripe::decode(form(
        gateway
            .request(Method::POST, path)?
            .header("Idempotency-Key", format!("ravan-membership-{id}")),
        &fields,
    )?)
    .await
}

async fn start(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(tier): Path<Uuid>,
    input: Option<Json<purchase_promotions::Choice>>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let app = std::env::var("APP_URL").map_err(|_| OFFLINE)?;
    let choice = input.map_or_else(purchase_promotions::Choice::default, |Json(choice)| choice);
    let record = enrollment(&db, user, tier, app.trim_end_matches('/'), &choice).await?;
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
        || session["livemode"] != stripe::livemode()
        || session["client_reference_id"] != id.to_string()
        || membership_id(session, "/metadata/ravan_membership")? != Some(id)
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
        WHERE id=$1 AND (checkout_session IS NULL OR checkout_session=$2) AND checkout_expires_at=$3
          AND ($4 OR purchase_promotion_version IS NULL OR
              ($5 AND unit_cents::bigint=$6 AND purchase_discount_cents::bigint=$7))")
        .bind(id).bind(remote).bind(checkout_expiry).bind(expired)
        .bind(session["currency"]=="cad").bind(session["amount_subtotal"].as_i64())
        .bind(session["total_details"]["amount_discount"].as_i64()).execute(db).await?;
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
        || invoice["livemode"] != stripe::livemode()
        || invoice["currency"] != "cad"
        || invoice["status"] != "paid"
        || invoice["lines"]["has_more"] != false
    {
        return Err(GATEWAY);
    }
    let mut tx = db.begin().await?;
    studio::cost::policy_lock(&mut tx).await?;
    let record = lock(&mut tx, id).await?;
    validate_subscription(&record, customer, subscription)?;
    if record.purchase_promotion_invoice.as_deref() == Some(invoice_id) {
        return Ok(());
    }
    if plan_changes::apply_paid(&mut tx, &record, invoice, invoice_id, subscription).await? {
        tx.commit().await?;
        return Ok(());
    }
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
    let discounted = purchase_promotions::initial_amount(&record, invoice, paid)?;
    if eligible.next().is_some()
        || end <= start
        || end - start > plan_changes::max_period(&record.billing_interval)
        || paid < discounted.unwrap_or(record.unit_cents)
    {
        return Err(GATEWAY);
    }
    if record.ended_at.is_some() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE membership_subscriptions SET stripe_subscription=$2,stripe_customer=$3,
        failed_invoice=CASE WHEN failed_invoice=$4 THEN NULL ELSE failed_invoice END WHERE id=$1",
    )
    .bind(id)
    .bind(subscription)
    .bind(customer)
    .bind(invoice_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO membership_subscription_invoices(invoice_id,subscription_id,starts_at,ends_at,paid_cents,billing_interval)
        VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
        .bind(invoice_id).bind(id).bind(start).bind(end).bind(paid).bind(&record.billing_interval).execute(&mut *tx).await?;
    if discounted.is_some() {
        purchase_promotions::attach_invoice(&mut tx, id, invoice_id).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn update_status(db: &PgPool, id: Uuid, data: &Value, event_time: i64) -> Result<()> {
    let customer = string(data, "/customer")?;
    let subscription = string(data, "/id")?;
    let canceled = matches!(string(data, "/status")?, "canceled" | "incomplete_expired");
    let scheduled = data["cancel_at_period_end"].as_bool().ok_or(GATEWAY)?;
    if data["livemode"] != stripe::livemode() {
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
        "invoice.paid" | "invoice.payment_failed" | "invoice.voided" => {
            "/parent/subscription_details/metadata/ravan_membership"
        }
        "customer.subscription.updated"
        | "customer.subscription.deleted"
        | "customer.subscription.created" => "/metadata/ravan_membership",
        _ => return Ok(false),
    };
    let Some(id) = membership_id(object, metadata)? else {
        return Ok(false);
    };
    match kind {
        "invoice.paid" => {
            invoice_paid(db, id, object).await?;
            if let Some(gateway) = stripe::Stripe::configured() {
                billing::sync_paid(db, &gateway, id, string(object, "/id")?).await?;
            }
        }
        "invoice.payment_failed" | "invoice.voided" => {
            plan_changes::record_failure(db, id, object, kind).await?
        }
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
        (SELECT coalesce(jsonb_agg(jsonb_build_object('id',id,'name',name,'subscription_cents',subscription_cents,'billing_interval',billing_interval)
            ORDER BY priority DESC,name),'[]') FROM membership_tiers WHERE enabled AND stripe_price_id IS NOT NULL),
        'subscription',(SELECT jsonb_build_object('tier',t.name,'id',t.id,'cancel_at_period_end',s.cancel_at_period_end,
            'confirmed',s.stripe_subscription IS NOT NULL,'change',(SELECT jsonb_build_object('id',c.id,'status',c.status)
                FROM membership_plan_changes c WHERE c.subscription_id=s.id AND c.status IN ('submitting','pending','payment_failed')),
            'billing_interval',s.billing_interval,'payment_failed',s.failed_invoice IS NOT NULL,'paid_through',(SELECT max(ends_at)
                FROM membership_dispute_adjusted_invoices WHERE subscription_id=s.id AND replaced_at IS NULL AND NOT dispute_held AND (paid_cents=0 OR refunded_cents<paid_cents)))
            FROM membership_subscriptions s JOIN membership_tiers t ON t.id=s.tier_id WHERE s.user_id=$1 AND ended_at IS NULL)
        ,'invoices',(SELECT coalesce(jsonb_agg(to_jsonb(i) ORDER BY starts_at DESC,invoice_id),'[]') FROM (
            SELECT i.invoice_id,i.starts_at,i.ends_at,i.paid_cents,i.refunded_cents,i.dispute_held
            FROM membership_dispute_adjusted_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
            WHERE s.user_id=$1 ORDER BY i.starts_at DESC,i.invoice_id LIMIT 100
        ) i))::text").bind(user).fetch_one(&db).await?;
    let mut payload = delivery::decode(&payload)?;
    payload["checkout_available"] = json!(available(&db).await?);
    payload["invoice_downloads_available"] = json!(stripe::Stripe::configured().is_some());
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

async fn reconcile_subscription(
    db: &PgPool,
    stripe: &stripe::Stripe,
    record: &Enrollment,
    supplied_session: Option<&str>,
) -> Result<()> {
    if supplied_session.is_some_and(|id| {
        !stripe::session_id(id)
            || record
                .checkout_session
                .as_deref()
                .is_some_and(|known| known != id)
    }) {
        return Err(bad());
    }
    let session_id = supplied_session.or(record.checkout_session.as_deref());
    let checkout_subscription = if let Some(session_id) = session_id {
        if !stripe::session_id(session_id) {
            return Err(GATEWAY);
        }
        let session: Value = stripe::decode(
            stripe.request(Method::GET, &format!("/checkout/sessions/{session_id}"))?,
        )
        .await?;
        if session["id"] != session_id {
            return Err(GATEWAY);
        }
        record_checkout(db, record.id, &session).await?;
        if session["status"] != "complete" {
            return Ok(());
        }
        Some(string(&session, "/subscription")?.to_owned())
    } else {
        None
    };

    let subscription = checkout_subscription
        .as_deref()
        .or(record.stripe_subscription.as_deref())
        .ok_or(Error(
            StatusCode::CONFLICT,
            "Provide the test Checkout Session ID for this attempt",
        ))?;
    if !provider_id(subscription, "sub_") {
        return Err(GATEWAY);
    }
    let state: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/subscriptions/{subscription}"))?)
            .await?;
    if state["id"] != subscription
        || membership_id(&state, "/metadata/ravan_membership")? != Some(record.id)
    {
        return Err(GATEWAY);
    }
    update_status(db, record.id, &state, Utc::now().timestamp()).await?;
    if matches!(
        state["status"].as_str(),
        Some("canceled" | "incomplete_expired")
    ) {
        return Ok(());
    }
    let Some(invoice_id) = state["latest_invoice"].as_str() else {
        return Ok(());
    };
    if !provider_id(invoice_id, "in_") {
        return Err(GATEWAY);
    }
    let invoice: Value =
        stripe::decode(stripe.request(Method::GET, &format!("/invoices/{invoice_id}"))?).await?;
    if invoice["id"] != invoice_id
        || membership_id(
            &invoice,
            "/parent/subscription_details/metadata/ravan_membership",
        )? != Some(record.id)
        || invoice
            .pointer("/parent/subscription_details/subscription")
            .and_then(Value::as_str)
            != Some(subscription)
    {
        return Err(GATEWAY);
    }
    plan_changes::recover_binding(db, record.id, &invoice).await?;
    match invoice["status"].as_str() {
        Some("paid") => {
            invoice_paid(db, record.id, &invoice).await?;
            billing::sync_paid(db, stripe, record.id, invoice_id).await?;
        }
        Some("void") => {
            plan_changes::record_failure(db, record.id, &invoice, "invoice.voided").await?
        }
        Some("open") if invoice["attempted"] == true => {
            plan_changes::record_failure(db, record.id, &invoice, "invoice.payment_failed").await?
        }
        _ => {}
    }
    Ok(())
}

async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
    Json(input): Json<Reconciliation>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.reconcile").await?;
    let stripe = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let record: Enrollment = sqlx::query_as(
        "SELECT * FROM membership_subscriptions
        WHERE user_id=$1 AND ended_at IS NULL",
    )
    .bind(user)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    reconcile_subscription(&db, &stripe, &record, input.checkout_session.as_deref()).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'membership.subscription.reconcile',
        jsonb_build_object('customer',$2::uuid,'enrollment',$3::uuid))")
        .bind(actor).bind(user).bind(record.id).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/account/membership/subscription",
            get(account).post(cancel),
        )
        .route(
            "/api/account/membership/subscription/{tier}",
            get(purchase_promotions::preview).post(start),
        )
        .merge(plan_changes::routes())
        .merge(billing::routes())
        .merge(invoice_documents::routes())
        .route(
            "/api/admin/membership/subscriptions/{user}/reconcile",
            post(reconcile),
        )
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn reconcile_imports_only_the_enrollment_bound_to_stripe(pool: PgPool) {
    let account = Uuid::new_v4();
    let tier = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let expires = Utc::now().timestamp() + 3600;
    sqlx::query(
        "INSERT INTO users(id,email,password_hash,display_name)
        VALUES($1,'subscription-reconcile@example.test','unused','Fixture')",
    )
    .bind(account)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,discount_basis_points,monthly_credits,configured_by)
        VALUES($1,'Fixture subscription',true,0,1000,5,$2)")
        .bind(tier).bind(account).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,checkout_expires_at)
        VALUES($1,$2,$3,'price_Fixture',1000,'http://localhost',to_timestamp($4))")
        .bind(attempt).bind(account).bind(tier).bind(expires).execute(&pool).await.unwrap();
    let make_checkout = move |session, owner: Uuid| {
        json!({"id":session,"status":"complete","mode":"subscription",
        "livemode":false,"expires_at":expires,"client_reference_id":owner,
        "metadata":{"ravan_membership":owner},"subscription":"sub_Fixture"})
    };
    let remote = Router::new()
        .route("/v1/checkout/sessions/cs_test_Wrong",get(move || async move {
            Json(make_checkout("cs_test_Wrong",Uuid::nil()))
        }))
        .route("/v1/checkout/sessions/cs_test_Fixture",get(move || async move {
            Json(make_checkout("cs_test_Fixture",attempt))
        }))
        .route("/v1/subscriptions/sub_Fixture",get(move || async move {
            Json(json!({"id":"sub_Fixture","customer":"cus_Fixture","status":"active","cancel_at_period_end":false,
                "livemode":false,"metadata":{"ravan_membership":attempt},"latest_invoice":"in_Fixture"}))
        }))
        .route("/v1/invoice_payments",get(|| async {
            Json(json!({"has_more":false,"data":[{"invoice":"in_Fixture","livemode":false,
                "status":"paid","currency":"cad","amount_paid":1050,
                "payment":{"type":"payment_intent","payment_intent":"pi_Recovery"}}]}))
        }))
        .route("/v1/payment_intents/pi_Recovery",get(|| async {
            Json(json!({"id":"pi_Recovery","livemode":false,"status":"succeeded","currency":"cad",
                "customer":"cus_Fixture","amount_received":1050}))
        }))
        .route("/v1/refunds",get(|| async { Json(json!({"has_more":false,"data":[]})) }))
        .route("/v1/invoices/in_Fixture",get(move || async move {
            Json(json!({"id":"in_Fixture","customer":"cus_Fixture","status":"paid","amount_paid":1050,"livemode":false,
                "currency":"cad","invoice_pdf":"https://pay.stripe.com/invoice/acct_Fixture/test_Paid/pdf?s=ap",
                "parent":{"subscription_details":{"subscription":"sub_Fixture",
                "metadata":{"ravan_membership":attempt}}},
                "lines":{"has_more":false,"data":[{"quantity":1,"amount":1000,"currency":"cad",
                    "period":{"start":expires-7200,"end":expires+86400*27},
                    "pricing":{"price_details":{"price":"price_Fixture"}},
                    "parent":{"subscription_item_details":{"subscription":"sub_Fixture","proration":false}}}]}}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap()).leak();
    let handler = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let stripe = stripe::Stripe::fixture(base);
    let load = || async {
        sqlx::query_as::<_, Enrollment>("SELECT * FROM membership_subscriptions WHERE id=$1")
            .bind(attempt)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert!(
        reconcile_subscription(&pool, &stripe, &load().await, Some("cs_test_Wrong"))
            .await
            .is_err()
    );
    assert!(load().await.checkout_session.is_none());
    reconcile_subscription(&pool, &stripe, &load().await, Some("cs_test_Fixture"))
        .await
        .unwrap();
    reconcile_subscription(&pool, &stripe, &load().await, None)
        .await
        .unwrap();
    let source: String = sqlx::query_scalar("SELECT source FROM effective_membership($1)")
        .bind(account)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(source, "subscription");
    let invoices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM membership_subscription_invoices WHERE subscription_id=$1",
    )
    .bind(attempt)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(invoices, 1);
    let allocation: (String, i32) = sqlx::query_as(
        "SELECT stripe_payment_intent,paid_cents FROM membership_subscription_payments WHERE invoice_id='in_Fixture'",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(allocation, ("pi_Recovery".into(), 1050));
    invoice_documents::verify_fixture(&pool, &stripe, account).await;
    handler.abort();
}

use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path},
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

mod disputes;
pub(super) mod eligibility;
pub(super) mod evidence;
pub(super) mod manual;
mod refund_allocation;
mod refund_requests;
pub(super) mod refunds;
mod stripe;
pub(crate) use stripe::bind_database as bind_stripe_database;
pub(super) use stripe::livemode as stripe_livemode;
pub(super) mod subscriptions;
pub(super) mod tax;
pub(super) mod tax_ledger;

const GATEWAY: Error = Error(
    StatusCode::BAD_GATEWAY,
    "Stripe could not confirm the payment state",
);
const OFFLINE: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "Stripe checkout is unavailable",
);
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "This order cannot use that Stripe action",
);
const MISSING: Error = Error(StatusCode::NOT_FOUND, "Payment record unavailable");

#[derive(FromRow)]
struct Payable {
    id: Uuid,
    order_id: Uuid,
    user_id: Uuid,
    price_version: Uuid,
    total_cents: i64,
    return_url: String,
    expires_at: DateTime<Utc>,
    stripe_session: Option<String>,
    stripe_intent: Option<String>,
    status: String,
}

#[derive(FromRow)]
struct Order {
    user_id: Uuid,
    checkout_key: Uuid,
    status: String,
    payment_method: String,
    subtotal_cents: i64,
    shipping_cents: i64,
    tax_cents: i64,
    total_cents: i64,
    expires_at: DateTime<Utc>,
}

fn private(value: Value) -> Response {
    ([("cache-control", "private, no-store")], Json(value)).into_response()
}

pub(super) fn configured() -> bool {
    stripe::Stripe::configured().is_some() && stripe::signing_key().is_some()
}

pub(super) async fn available(db: &PgPool) -> Result<bool> {
    Ok(configured()
        && sqlx::query_scalar::<_, bool>("SELECT stripe_enabled FROM payment_settings")
            .fetch_one(db)
            .await?)
}

async fn locked_order(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    owner: Option<Uuid>,
) -> Result<Order> {
    sqlx::query_as("SELECT user_id,checkout_key,status,payment_method,subtotal_cents,shipping_cents,tax_cents,total_cents,expires_at
        FROM commerce_orders WHERE id=$1 AND ($2::uuid IS NULL OR user_id=$2) FOR UPDATE")
        .bind(order).bind(owner).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

async fn prepare(db: &PgPool, order: Uuid, owner: Uuid, return_url: &str) -> Result<Payable> {
    let mut tx = db.begin().await?;
    let o = locked_order(&mut tx, order, Some(owner)).await?;
    if o.status != "awaiting_payment" {
        return Err(CONFLICT);
    }
    if let Some(p) =
        sqlx::query_as::<_, Payable>("SELECT * FROM commerce_payables WHERE order_id=$1")
            .bind(order)
            .fetch_optional(&mut *tx)
            .await?
    {
        return Ok(p);
    }

    eligibility::require(&mut tx, order, Some("stripe")).await?;
    let enabled =
        sqlx::query_scalar::<_, bool>("SELECT stripe_enabled FROM payment_settings FOR SHARE")
            .fetch_one(&mut *tx)
            .await?;
    let now = Utc::now();
    let latest = now + chrono::Duration::hours(1);
    let expires = o.expires_at.min(latest).timestamp();
    let expiration = DateTime::from_timestamp(expires, 0).ok_or_else(bad)?;
    if manual::received(&mut tx, order).await? > 0 {
        return Err(CONFLICT);
    }
    if !enabled {
        return Err(OFFLINE);
    }
    if !matches!(
        o.payment_method.as_str(),
        "cash_on_collection" | "bank_transfer" | "stripe"
    ) || expiration <= now + chrono::Duration::minutes(33)
        || !(50..=99_999_999).contains(&o.total_cents)
    {
        return Err(CONFLICT);
    }
    let p = sqlx::query_as(
        "INSERT INTO commerce_payables(id,order_id,user_id,price_version,currency,subtotal_cents,tax_cents,total_cents,return_url,expires_at,shipping_cents)
         VALUES($1,$2,$3,$4,'CAD',$5,$6,$7,$8,$9,$10) RETURNING *"
    ).bind(Uuid::new_v4()).bind(order).bind(owner).bind(o.checkout_key).bind(o.subtotal_cents)
        .bind(o.tax_cents).bind(o.total_cents).bind(return_url).bind(expiration).bind(o.shipping_cents).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE commerce_orders SET payment_method='stripe',updated_at=now() WHERE id=$1")
        .bind(order)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(p)
}

async fn payable(db: &PgPool, order: Uuid, owner: Option<Uuid>) -> Result<Payable> {
    sqlx::query_as(
        "SELECT * FROM commerce_payables WHERE order_id=$1 AND ($2::uuid IS NULL OR user_id=$2)",
    )
    .bind(order)
    .bind(owner)
    .fetch_optional(db)
    .await?
    .ok_or(MISSING)
}

fn validate(p: &Payable, session: &stripe::Session) -> Result<()> {
    if !stripe::session_id(&session.id)
        || session.mode != "payment"
        || session.livemode != stripe::livemode()
        || session.currency != "cad"
        || session.amount_total != p.total_cents
        || session.client_reference_id != p.id.to_string()
        || session.metadata.payable != p.id
        || session.metadata.customer != p.user_id
        || session.metadata.price_version != p.price_version
        || session.expires_at != p.expires_at.timestamp()
        || p.stripe_session
            .as_ref()
            .is_some_and(|id| id != &session.id)
        || (session.payment_status == "paid"
            && p.stripe_intent
                .as_ref()
                .is_some_and(|id| session.payment_intent.as_ref() != Some(id)))
    {
        return Err(GATEWAY);
    }
    Ok(())
}

async fn apply(
    db: &PgPool,
    session: &stripe::Session,
    event: Option<(&str, &str)>,
    cancel: bool,
) -> Result<()> {
    let mut tx = db.begin().await?;
    let order: Option<Uuid> =
        sqlx::query_scalar("SELECT order_id FROM commerce_payables WHERE id=$1")
            .bind(session.metadata.payable)
            .fetch_optional(&mut *tx)
            .await?;
    let order = order.ok_or(MISSING)?;
    let o = locked_order(&mut tx, order, None).await?;
    let p: Payable = sqlx::query_as("SELECT * FROM commerce_payables WHERE order_id=$1 FOR UPDATE")
        .bind(order)
        .fetch_one(&mut *tx)
        .await?;
    validate(&p, session)?;
    if o.payment_method != "stripe"
        || o.checkout_key != p.price_version
        || o.user_id != p.user_id
        || o.total_cents != p.total_cents
    {
        return Err(CONFLICT);
    }
    if let Some((id, kind)) = event {
        let inserted = sqlx::query(
            "INSERT INTO payment_events(provider_event_id,event_type,payable_id)
            VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(kind)
        .bind(p.id)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            return Ok(());
        }
    }
    if matches!(p.status.as_str(), "paid" | "expired") {
        // A terminal state never regresses on a delayed event.
        if session.payment_status == "paid" && p.status == "expired" {
            return Err(CONFLICT);
        }
        tx.commit().await?;
        return Ok(());
    }
    if o.status != "awaiting_payment" {
        return Err(CONFLICT);
    }
    let (status, intent, order_status) =
        match (session.status.as_str(), session.payment_status.as_str()) {
            ("complete", "paid") => {
                let id = session
                    .payment_intent
                    .as_deref()
                    .filter(|id| stripe::intent_id(id))
                    .ok_or(GATEWAY)?;
                ("paid", Some(id), Some("paid"))
            }
            ("expired", "unpaid") => (
                "expired",
                None,
                Some(if cancel { "cancelled" } else { "expired" }),
            ),
            ("open" | "complete", "unpaid") => ("open", None, None),
            _ => return Err(GATEWAY),
        };
    sqlx::query("UPDATE commerce_payables SET stripe_session=$2,stripe_intent=$3,status=$4,updated_at=now() WHERE id=$1")
        .bind(p.id).bind(&session.id).bind(intent).bind(status).execute(&mut *tx).await?;
    if let Some(status) = order_status {
        orders::set_status(&mut tx, order, status, None).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn begin(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let app = std::env::var("APP_URL").map_err(|_| OFFLINE)?;
    let p = prepare(&db, id, user, app.trim_end_matches('/')).await?;
    let session = if let Some(session) = &p.stripe_session {
        gateway.retrieve(session).await?
    } else {
        // Keep retries inside Stripe's idempotency lifetime and minimum expiry window.
        if p.expires_at <= Utc::now() + chrono::Duration::minutes(32) {
            return Err(CONFLICT);
        }
        gateway.create(&p).await?
    };
    validate(&p, &session)?;
    apply(&db, &session, None, false).await?;
    if session.status == "open" && session.payment_status == "unpaid" {
        return Ok(private(
            json!({"url":stripe::checkout_url(&session).ok_or(GATEWAY)?}),
        ));
    }
    Ok(private(json!({"url":null})))
}

async fn cancel_stripe(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if orders::cancel_unstarted_stripe(&db, id, user).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let p = payable(&db, id, Some(user)).await?;
    if p.status == "expired" {
        return Ok(StatusCode::NO_CONTENT);
    }
    if p.status != "open" {
        return Err(CONFLICT);
    }
    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let session = gateway
        .expire(p.stripe_session.as_deref().ok_or(CONFLICT)?)
        .await?;
    validate(&p, &session)?;
    apply(&db, &session, None, true).await?;
    if session.status != "expired" {
        return Err(CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Webhook {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    livemode: bool,
    created: Option<i64>,
    data: WebhookData,
}
#[derive(Deserialize)]
struct WebhookData {
    object: Value,
}

async fn webhook(State(db): State<PgPool>, h: HeaderMap, body: Bytes) -> Result<StatusCode> {
    let secret = stripe::signing_key().ok_or(OFFLINE)?;
    stripe::verify(&h, &body, secret, Utc::now().timestamp())?;
    let event: Webhook = serde_json::from_slice(&body).map_err(|_| bad())?;
    if event.livemode != stripe::livemode() {
        return Err(bad());
    }
    if !event.id.starts_with("evt_")
        || event.id.len() > 180
        || !event
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(bad());
    }
    if matches!(
        event.kind.as_str(),
        "charge.dispute.created"
            | "charge.dispute.updated"
            | "charge.dispute.closed"
            | "charge.dispute.funds_withdrawn"
            | "charge.dispute.funds_reinstated"
    ) {
        disputes::ingest(
            &db,
            &event.id,
            &event.kind,
            event.created,
            event.data.object,
        )
        .await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    if matches!(
        event.kind.as_str(),
        "refund.created" | "refund.updated" | "refund.failed"
    ) {
        if event
            .data
            .object
            .pointer("/metadata/ravan_refund")
            .is_some()
        {
            refunds::on_webhook(&db, event.data.object, &event.id, &event.kind).await?;
        } else {
            subscriptions::billing::on_refund_event(&db, &event.data.object).await?;
        }
        return Ok(StatusCode::NO_CONTENT);
    }
    if subscriptions::webhook(&db, &event.kind, &event.data.object, event.created).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    if !matches!(
        event.kind.as_str(),
        "checkout.session.completed"
            | "checkout.session.expired"
            | "checkout.session.async_payment_succeeded"
    ) {
        return Ok(StatusCode::NO_CONTENT);
    }
    if event.data.object.pointer("/metadata/payable").is_none() {
        return Ok(StatusCode::NO_CONTENT);
    }
    let session = serde_json::from_value(event.data.object).map_err(|_| bad())?;
    match apply(&db, &session, Some((&event.id, &event.kind)), false).await {
        Ok(()) | Err(Error(StatusCode::NOT_FOUND, _)) => Ok(StatusCode::NO_CONTENT),
        Err(error) => Err(error),
    }
}

async fn settings(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "payments.configure").await?;
    let enabled: bool = sqlx::query_scalar("SELECT stripe_enabled FROM payment_settings")
        .fetch_one(&db)
        .await?;
    Ok(private(
        json!({"enabled":enabled,"livemode":stripe::livemode(),"configured":stripe::Stripe::configured().is_some() && stripe::signing_key().is_some()}),
    ))
}

#[derive(Deserialize)]
struct Settings {
    enabled: bool,
}

async fn save_settings(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Settings>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.configure").await?;
    if input.enabled {
        if stripe::signing_key().is_none() {
            return Err(OFFLINE);
        }
        stripe::Stripe::configured()
            .ok_or(OFFLINE)?
            .connection()
            .await?;
    }
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE payment_settings SET stripe_enabled=$1")
        .bind(input.enabled)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details)
        VALUES($1,'commerce.stripe.settings',jsonb_build_object('enabled',$2::boolean))",
    )
    .bind(actor)
    .bind(input.enabled)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn connection(State(db): State<PgPool>, h: HeaderMap) -> Result<StatusCode> {
    origin(&h)?;
    staff::permission(&db, &h, "payments.configure").await?;
    stripe::Stripe::configured()
        .ok_or(OFFLINE)?
        .connection()
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn inspect(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    staff::permission(&db, &h, "payments.reconcile").await?;
    let p = payable(&db, id, None).await?;
    let history: String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(e) ORDER BY e.received_at DESC),'[]')::text
        FROM (SELECT provider_event_id,event_type,received_at FROM payment_events WHERE payable_id=$1
              ORDER BY received_at DESC LIMIT 50) e").bind(p.id).fetch_one(&db).await?;
    let history: Value = serde_json::from_str(&history).map_err(|_| bad())?;
    Ok(private(
        json!({"status":p.status,"session":p.stripe_session,"events":history}),
    ))
}

#[derive(Deserialize)]
struct Reconcile {
    session: Option<String>,
}

async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Reconcile>,
) -> Result<StatusCode> {
    origin(&h)?;
    staff::permission(&db, &h, "payments.reconcile").await?;
    let p = payable(&db, id, None).await?;
    let session = input
        .session
        .as_deref()
        .or(p.stripe_session.as_deref())
        .ok_or(CONFLICT)?;
    let session = stripe::Stripe::configured()
        .ok_or(OFFLINE)?
        .retrieve(session)
        .await?;
    validate(&p, &session)?;
    apply(&db, &session, None, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn reconcile_due(db: &PgPool) -> Result<()> {
    let Some(gateway) = stripe::Stripe::configured() else {
        return Ok(());
    };
    let due: Vec<String> = sqlx::query_scalar(
        "UPDATE commerce_payables SET updated_at=now() WHERE id IN (
         SELECT id FROM commerce_payables WHERE status='open' AND expires_at<=now() AND updated_at<now()-interval '5 minutes'
         AND stripe_session IS NOT NULL ORDER BY updated_at LIMIT 5 FOR UPDATE SKIP LOCKED)
         RETURNING stripe_session"
    ).fetch_all(db).await?;
    for id in due {
        if let Ok(session) = gateway.retrieve(&id).await
            && apply(db, &session, None, false).await.is_err()
        {
            eprintln!("Stripe payment reconciliation needs staff attention");
        }
    }
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/orders/{id}/stripe", post(begin))
        .route("/api/orders/{id}/stripe/cancel", post(cancel_stripe))
        .route(
            "/api/payments/stripe/webhook",
            post(webhook).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .merge(subscriptions::routes())
        .route(
            "/api/admin/commerce/stripe",
            get(settings).post(save_settings),
        )
        .route("/api/admin/commerce/stripe/connection", post(connection))
        .route(
            "/api/admin/orders/{id}/stripe",
            get(inspect).post(reconcile),
        )
        .merge(disputes::routes())
        .merge(eligibility::routes())
        .merge(evidence::routes())
        .merge(manual::routes())
        .merge(refunds::routes())
        .merge(refund_requests::routes())
        .merge(tax_ledger::routes())
}

#[cfg(test)]
mod tests;

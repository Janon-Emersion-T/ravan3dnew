use super::*;
use serde::Deserialize;
use sqlx::{Postgres, Transaction};

type Tx<'a> = Transaction<'a, Postgres>;

#[derive(sqlx::FromRow)]
struct Allowance {
    tier: Uuid,
    actor: Uuid,
    amount: i32,
    invoice: Option<String>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub(super) async fn ensure_monthly_credit(tx: &mut Tx<'_>, user: Uuid) -> Result<()> {
    let tier: Option<Allowance> = sqlx::query_as(
        "SELECT m.id AS tier,m.configured_by AS actor,m.monthly_credits AS amount,cycle.invoice_id AS invoice,cycle.ends_at AS expires_at
         FROM effective_membership($1) m
         LEFT JOIN LATERAL (
            SELECT i.invoice_id,CASE WHEN i.billing_interval='year'
                THEN least(i.ends_at,(date_trunc('month',now() AT TIME ZONE 'UTC')+interval '1 month') AT TIME ZONE 'UTC')
                ELSE i.ends_at END AS ends_at,i.billing_interval
              FROM membership_subscriptions s
              JOIN membership_subscription_invoices i ON i.subscription_id=s.id
              WHERE m.source='subscription' AND s.user_id=$1 AND s.ended_at IS NULL
                AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL
                AND (i.paid_cents=0 OR i.refunded_cents<i.paid_cents)
              ORDER BY i.starts_at DESC LIMIT 1
         ) cycle ON true
         WHERE m.monthly_credits>0 AND NOT EXISTS(
            SELECT 1 FROM membership_monthly_grants WHERE user_id=$1
                AND (month=(date_trunc('month',now() AT TIME ZONE 'UTC'))::date
                    OR (cycle.billing_interval='month' AND stripe_invoice=cycle.invoice_id)))",
    )
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(Allowance {
        tier,
        actor,
        amount,
        invoice,
        expires_at,
    }) = tier
    else {
        return Ok(());
    };
    let grant = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
        VALUES($1,$2,$3,$4,'Monthly membership credits',
            coalesce($5,(date_trunc('month',now() AT TIME ZONE 'UTC')+interval '1 month') AT TIME ZONE 'UTC'))",
    )
    .bind(grant)
    .bind(user)
    .bind(actor)
    .bind(amount)
    .bind(expires_at)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO membership_monthly_grants(user_id,month,tier_id,grant_id,stripe_invoice)
        VALUES($1,date_trunc('month',now() AT TIME ZONE 'UTC')::date,$2,$3,$4)",
    )
    .bind(user)
    .bind(tier)
    .bind(grant)
    .bind(invoice)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Deserialize, serde::Serialize)]
struct Tier {
    #[serde(skip_serializing_if = "Option::is_none")]
    pricing: Option<service_pricing::Pricing>,
    id: Uuid,
    name: String,
    enabled: bool,
    priority: i32,
    spend_floor_cents: Option<i64>,
    discount_basis_points: i32,
    monthly_credits: i32,
    stripe_price_id: Option<String>,
    subscription_cents: Option<i32>,
    #[serde(default = "default_interval")]
    billing_interval: String,
}

fn default_interval() -> String {
    "month".to_owned()
}

#[derive(Deserialize)]
struct Assignment {
    user_id: Uuid,
    tier_id: Option<Uuid>,
}

async fn user_status(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    let row: Option<String> = sqlx::query_scalar(
        "SELECT (to_jsonb(t)-'configured_by'-'price_floor_cents')::text FROM effective_membership($1) t",
    )
    .bind(user)
    .fetch_optional(&db)
    .await?;
    Ok(delivery::private(match row {
        Some(raw) => delivery::decode(&raw)?,
        None => serde_json::Value::Null,
    }))
}

async fn admin_tiers(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "memberships.manage").await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(t)-'configured_by'-'price_floor_cents' ORDER BY priority DESC,name,id),'[]')::text
        FROM membership_tiers t").fetch_one(&db).await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn save_tier(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(tier): Json<Tier>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "memberships.manage").await?;
    let name = addresses::clean(&tier.name, 100, false)?;
    if !(0..=10_000).contains(&tier.priority)
        || !(0..=5000).contains(&tier.discount_basis_points)
        || !(0..=1000).contains(&tier.monthly_credits)
        || !matches!(tier.billing_interval.as_str(), "month" | "year")
        || tier.stripe_price_id.is_some() != tier.subscription_cents.is_some()
        || tier
            .stripe_price_id
            .as_deref()
            .is_some_and(|price| !payments::subscriptions::price_id(price))
        || tier
            .subscription_cents
            .is_some_and(|cents| !(50..=9_999_999).contains(&cents))
        || tier
            .spend_floor_cents
            .is_some_and(|v| !(0..=1_000_000_000).contains(&v))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let (price, floor, member) = service_pricing::configure(
        &db,
        &h,
        tier.pricing.as_ref(),
        i64::from(tier.subscription_cents.unwrap_or_default()),
    )
    .await?;
    if member || price != i64::from(tier.subscription_cents.unwrap_or_default()) {
        return Err(bad());
    }
    let saved = sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,spend_floor_cents,discount_basis_points,monthly_credits,configured_by,stripe_price_id,subscription_cents,billing_interval,price_floor_cents)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,enabled=excluded.enabled,priority=excluded.priority,
         spend_floor_cents=excluded.spend_floor_cents,discount_basis_points=excluded.discount_basis_points,
         monthly_credits=excluded.monthly_credits,configured_by=excluded.configured_by,
        stripe_price_id=excluded.stripe_price_id,subscription_cents=excluded.subscription_cents,billing_interval=excluded.billing_interval,price_floor_cents=excluded.price_floor_cents")
        .bind(tier.id).bind(name).bind(tier.enabled).bind(tier.priority).bind(tier.spend_floor_cents)
        .bind(tier.discount_basis_points).bind(tier.monthly_credits).bind(actor)
        .bind(&tier.stripe_price_id).bind(tier.subscription_cents).bind(&tier.billing_interval).bind(floor as i32).execute(&mut *tx).await;
    if saved
        .as_ref()
        .err()
        .and_then(sqlx::Error::as_database_error)
        .is_some_and(|error| error.is_unique_violation())
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "This Stripe price is already assigned to a tier",
        ));
    }
    saved?;
    audit(&mut tx, actor, "membership.tier", json!(tier)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_assignment(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Assignment>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "memberships.manage").await?;
    let mut tx = db.begin().await?;
    if let Some(tier) = input.tier_id {
        let changed=sqlx::query("INSERT INTO membership_assignments(user_id,tier_id,actor)
          SELECT u.id,t.id,$3 FROM users u CROSS JOIN membership_tiers t
          WHERE u.id=$1 AND t.id=$2 AND t.enabled AND NOT EXISTS(
              SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=u.id AND r.is_staff)
          ON CONFLICT(user_id) DO UPDATE SET tier_id=excluded.tier_id,actor=excluded.actor,assigned_at=now()")
          .bind(input.user_id).bind(tier).bind(actor).execute(&mut *tx).await?;
        if changed.rows_affected() == 0 {
            return Err(bad());
        }
    } else {
        sqlx::query("DELETE FROM membership_assignments WHERE user_id=$1")
            .bind(input.user_id)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        actor,
        "membership.assignment",
        json!({"user":input.user_id,"tier":input.tier_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    tx: &mut Tx<'_>,
    actor: Uuid,
    event: &str,
    details: serde_json::Value,
) -> Result<()> {
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,$2,$3::jsonb)")
        .bind(actor)
        .bind(event)
        .bind(details.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/account/membership", get(user_status))
        .route(
            "/api/admin/membership/tiers",
            get(admin_tiers).post(save_tier),
        )
        .route("/api/admin/membership/assignments", post(save_assignment))
}

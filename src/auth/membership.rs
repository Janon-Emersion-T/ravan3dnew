use super::*;
use serde::Deserialize;
use sqlx::{Postgres, Transaction};

type Tx<'a> = Transaction<'a, Postgres>;

pub(super) async fn ensure_monthly_credit(tx: &mut Tx<'_>, user: Uuid) -> Result<()> {
    let tier:Option<(Uuid,Uuid,i32)>=sqlx::query_as(
        "SELECT id,configured_by,monthly_credits FROM effective_membership($1) WHERE monthly_credits>0
         AND NOT EXISTS(SELECT 1 FROM membership_monthly_grants WHERE user_id=$1
             AND month=(date_trunc('month',now() AT TIME ZONE 'UTC'))::date)"
    ).bind(user).fetch_optional(&mut **tx).await?;
    let Some((tier, actor, amount)) = tier else {
        return Ok(());
    };
    let grant = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
        VALUES($1,$2,$3,$4,'Monthly membership credits',
            (date_trunc('month',now() AT TIME ZONE 'UTC')+interval '1 month') AT TIME ZONE 'UTC')",
    )
    .bind(grant)
    .bind(user)
    .bind(actor)
    .bind(amount)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO membership_monthly_grants(user_id,month,tier_id,grant_id)
        VALUES($1,date_trunc('month',now() AT TIME ZONE 'UTC')::date,$2,$3)",
    )
    .bind(user)
    .bind(tier)
    .bind(grant)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Deserialize, serde::Serialize)]
struct Tier {
    id: Uuid,
    name: String,
    enabled: bool,
    priority: i32,
    spend_floor_cents: Option<i64>,
    discount_basis_points: i32,
    monthly_credits: i32,
}

#[derive(Deserialize)]
struct Assignment {
    user_id: Uuid,
    tier_id: Option<Uuid>,
}

async fn user_status(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    let row: Option<String> = sqlx::query_scalar(
        "SELECT (to_jsonb(t)-'configured_by')::text FROM effective_membership($1) t",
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
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(t)-'configured_by' ORDER BY priority DESC,name,id),'[]')::text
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
        || tier
            .spend_floor_cents
            .is_some_and(|v| !(0..=1_000_000_000).contains(&v))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,spend_floor_cents,discount_basis_points,monthly_credits,configured_by)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,enabled=excluded.enabled,priority=excluded.priority,
         spend_floor_cents=excluded.spend_floor_cents,discount_basis_points=excluded.discount_basis_points,
         monthly_credits=excluded.monthly_credits,configured_by=excluded.configured_by")
        .bind(tier.id).bind(name).bind(tier.enabled).bind(tier.priority).bind(tier.spend_floor_cents)
        .bind(tier.discount_basis_points).bind(tier.monthly_credits).bind(actor).execute(&mut *tx).await?;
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

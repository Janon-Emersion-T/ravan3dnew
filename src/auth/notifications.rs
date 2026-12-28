use super::*;
use axum::extract::Path;
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction};

const MANAGE: &str = "notifications.manage";
type Tx<'a> = Transaction<'a, Postgres>;

pub(super) async fn for_order(
    tx: &mut Tx<'_>,
    order: Uuid,
    event: &str,
    key: String,
    status: &str,
) -> Result<()> {
    sqlx::query(
        "WITH queued AS (
            INSERT INTO studio_notifications(id,user_id,event,event_key,body,order_id,audience)
            SELECT gen_random_uuid(),o.user_id,t.event,$3,replace(t.body,'{status}',$4),o.id,'customer'
            FROM commerce_orders o JOIN notification_templates t ON t.event=$2 AND t.enabled
            WHERE o.id=$1 ON CONFLICT(user_id,event_key) DO NOTHING RETURNING id,user_id,body,event
         )
         INSERT INTO email_outbox(id,recipient,subject,body)
         SELECT q.id,u.email,t.subject,q.body FROM queued q JOIN users u ON u.id=q.user_id AND u.status='active' AND u.email_verified_at IS NOT NULL
         JOIN notification_templates t ON t.event=q.event AND t.email_enabled
         JOIN notification_preferences p ON p.user_id=u.id AND p.order_email",
    )
    .bind(order).bind(event).bind(key).bind(status)
    .execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn for_partner(
    tx: &mut Tx<'_>,
    assignment: Uuid,
    event: &str,
    key: String,
    status: &str,
) -> Result<()> {
    sqlx::query(
        "WITH queued AS (
            INSERT INTO studio_notifications(id,user_id,event,event_key,body,assignment_id,audience)
            SELECT gen_random_uuid(),m.user_id,t.event,$3,replace(t.body,'{status}',$4),a.id,'partner'
            FROM manufacturing_assignments a JOIN manufacturing_partner_offers o ON o.id=a.offer_id
            JOIN manufacturing_partner_accounts m ON m.partner_id=o.partner_id AND m.enabled
            JOIN users u ON u.id=m.user_id AND u.status='active' AND u.email_verified_at IS NOT NULL
            JOIN notification_templates t ON t.event=$2 AND t.enabled
            WHERE a.id=$1 AND a.channel='portal'
            ON CONFLICT(user_id,event_key) DO NOTHING RETURNING id,user_id,body,event
         )
         INSERT INTO email_outbox(id,recipient,subject,body)
         SELECT q.id,u.email,t.subject,q.body FROM queued q JOIN users u ON u.id=q.user_id
         JOIN notification_templates t ON t.event=q.event AND t.email_enabled
         JOIN notification_preferences p ON p.user_id=u.id AND p.partner_email",
    )
    .bind(assignment).bind(event).bind(key).bind(status)
    .execute(&mut **tx).await?;
    Ok(())
}

#[derive(Serialize, Deserialize, FromRow)]
struct Settings {
    order_email: bool,
    partner_email: bool,
}

async fn preferences(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let settings:Settings = sqlx::query_as(
        "SELECT coalesce(p.order_email,false) AS order_email,coalesce(p.partner_email,false) AS partner_email
         FROM users u LEFT JOIN notification_preferences p ON p.user_id=u.id WHERE u.id=$1",
    )
    .bind(user).fetch_one(&db).await?;
    Ok(delivery::private(json!(settings)))
}

async fn save_preferences(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(settings): Json<Settings>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    sqlx::query(
        "INSERT INTO notification_preferences(user_id,order_email,partner_email) VALUES($1,$2,$3)
         ON CONFLICT(user_id) DO UPDATE SET order_email=excluded.order_email,partner_email=excluded.partner_email",
    )
    .bind(user).bind(settings.order_email).bind(settings.partner_email).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(n) ORDER BY created_at DESC,id),'[]')::text FROM (
         SELECT id,order_id,project_id,event,body,read_at,created_at FROM studio_notifications
         WHERE user_id=$1 AND audience='customer' ORDER BY created_at DESC,id LIMIT 100
        ) n",
    )
    .bind(user)
    .fetch_one(&db)
    .await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn read(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    sqlx::query("UPDATE studio_notifications SET read_at=coalesce(read_at,now()) WHERE user_id=$1 AND id=$2 AND audience='customer'")
        .bind(user).bind(id).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Serialize, FromRow)]
struct Template {
    event: String,
    subject: String,
    body: String,
    enabled: bool,
    email_enabled: bool,
}

async fn templates(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, MANAGE).await?;
    let rows: Vec<Template> = sqlx::query_as("SELECT * FROM notification_templates ORDER BY event")
        .fetch_all(&db)
        .await?;
    Ok(delivery::private(json!(rows)))
}

async fn update_template(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Template>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE).await?;
    let subject = addresses::clean(&input.subject, 120, false)?;
    let body = addresses::clean(&input.body, 800, false)?;
    let mut tx = db.begin().await?;
    let updated=sqlx::query("UPDATE notification_templates SET subject=$2,body=$3,enabled=$4,email_enabled=$5 WHERE event=$1")
        .bind(&input.event).bind(subject).bind(body).bind(input.enabled).bind(input.email_enabled)
        .execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(bad());
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'notifications.template.update',
        jsonb_build_object('template',$2::text))")
        .bind(actor).bind(input.event).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn email_status(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, MANAGE).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('queued',count(*) FILTER (WHERE sent_at IS NULL AND attempts<8),
         'failed',count(*) FILTER (WHERE sent_at IS NULL AND attempts>=8),
         'sent',count(*) FILTER (WHERE sent_at IS NOT NULL),
         'latest_failure',max(last_failed_at))::text FROM email_outbox",
    )
    .fetch_one(&db)
    .await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/account/notifications", get(list))
        .route("/api/account/notifications/{id}/read", post(read))
        .route(
            "/api/account/notification-preferences",
            get(preferences).post(save_preferences),
        )
        .route("/api/admin/notifications/email-status", get(email_status))
        .route(
            "/api/admin/notifications/templates",
            get(templates).post(update_template),
        )
}

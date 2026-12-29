use super::*;
use serde_json::Value;
use sqlx::{Postgres, Transaction};

mod admin;
mod assistant_budget;
mod assistant_policy;
pub(super) mod cost;
mod credentials;
pub(super) mod credit_sales;
pub(super) mod design_payments;
mod design_revisions;
pub(super) mod digital_sales;
mod estimate;
mod files;
mod fonts;
mod generation_prices;
pub(crate) mod geometry;
mod jobs;
mod materials;
mod model_exports;
mod operations;
mod print_diagnostics;
mod processing;
mod professional_digital;
mod projects;
mod provider;
mod public_digital;
mod revision_allowances;
pub(super) mod services;
mod slicer;
mod spec;
mod talk;
mod version_metadata;

type Tx<'a> = Transaction<'a, Postgres>;

const UNAVAILABLE: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "This Studio service is unavailable",
);
const MISSING: Error = Error(StatusCode::NOT_FOUND, "Studio record unavailable");
const CHANGED: Error = Error(
    StatusCode::CONFLICT,
    "This Studio record changed. Refresh and try again.",
);

fn parse(raw: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|_| UNAVAILABLE)
}

fn encode(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| bad())
}

fn private(value: Value) -> Response {
    ([("cache-control", "private, no-store")], Json(value)).into_response()
}

fn clean(value: &str, max: usize, empty: bool) -> Result<&str> {
    let value = value.trim();
    if value.len() > max || (!empty && value.is_empty()) || value.contains('\0') {
        return Err(bad());
    }
    Ok(value)
}

async fn owner(db: &PgPool, h: &HeaderMap) -> Result<Uuid> {
    Ok(customer(db, h).await?.0)
}

async fn audit(tx: &mut Tx<'_>, actor: Uuid, event: &str, details: Value) -> Result<()> {
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES ($1,$2,$3::jsonb)")
        .bind(actor)
        .bind(event)
        .bind(encode(&details)?)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn notify(
    tx: &mut Tx<'_>,
    user: Uuid,
    project: Uuid,
    event: &str,
    event_key: &str,
    body: &str,
) -> Result<()> {
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO studio_notifications(id,user_id,project_id,event,event_key,body)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(user_id,event_key) DO NOTHING",
    )
    .bind(id)
    .bind(user)
    .bind(project)
    .bind(event)
    .bind(event_key)
    .bind(body)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 1 {
        sqlx::query(
            "INSERT INTO email_outbox(id,recipient,subject,body)
             SELECT $1,u.email,'Ravan3D Creation Studio',$3 FROM users u CROSS JOIN studio_settings s
             LEFT JOIN studio_customer_preferences preferences ON preferences.user_id=u.id
             WHERE u.id=$2 AND s.customer_email
               AND (CASE WHEN $4 IN ('generation_failed','processing_failed') THEN coalesce(preferences.failure_email,true)
                    ELSE coalesce(preferences.completion_email,true) END)
               AND ($4 IN ('generation_completed','print_check_completed','design_approved','quotation','quote_expiring',
                    'design_request_received','designer_assigned','designer_reassigned','designer_unassigned','design_revision',
                    'design_revision_approved','design_revision_feedback','design_revision_rejected','processing_completed','manufacturing_quote_accepted')
                    OR ($4 IN ('generation_failed','processing_failed') AND s.failure_email))",
        ).bind(id).bind(user).bind(body).bind(event).execute(&mut **tx).await?;
    }
    Ok(())
}

pub(super) fn routes(db: PgPool) -> Router<PgPool> {
    projects::routes()
        .merge(files::routes())
        .merge(fonts::routes())
        .merge(materials::routes())
        .merge(design_revisions::routes())
        .merge(revision_allowances::routes())
        .merge(professional_digital::routes())
        .merge(print_diagnostics::routes())
        .merge(version_metadata::routes())
        .merge(model_exports::routes())
        .merge(talk::routes())
        .merge(assistant_budget::routes())
        .merge(credit_sales::routes())
        .merge(design_payments::routes())
        .merge(digital_sales::routes())
        .merge(public_digital::routes())
        .merge(generation_prices::routes())
        .merge(jobs::routes())
        .merge(processing::routes())
        .merge(services::routes())
        .merge(slicer::routes())
        .merge(admin::routes())
        .merge(operations::routes())
        .layer(axum::middleware::from_fn_with_state(
            db,
            operations::rate_limit,
        ))
}

pub(crate) async fn worker(db: PgPool) {
    tokio::join!(jobs::worker(db.clone()), slicer::worker(db));
}

use super::*;
use chrono::{DateTime, Utc};
use sqlx::{FromRow, Postgres, Transaction};

const MANAGE_WORKFLOW: &str = "manufacturing.workflow.manage";
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "Reload the assignment before changing its progress",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize, Serialize, FromRow)]
struct Policy {
    revision: i64,
    preparation: bool,
    post_processing: bool,
    packaging: bool,
    partner_progress: bool,
    require_inspection: bool,
}

#[derive(Deserialize)]
pub(super) struct Progress {
    state: String,
    note: String,
    #[serde(default)]
    pub(super) confirm_unproduced: bool,
    revision: Option<i64>,
    estimated_completion: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct Assignment {
    state: String,
    destination: String,
    production_started: bool,
    allocation_released: bool,
    progress_revision: i64,
    inspection_cycle: i64,
    estimated_completion: Option<DateTime<Utc>>,
}

pub(super) async fn record(
    tx: &mut Tx<'_>,
    id: Uuid,
    actor: Uuid,
    partner: Option<Uuid>,
    input: Progress,
) -> Result<()> {
    let portal = partner.is_some();
    let note = note_text(&input.note, 1000, true)?;
    let order: Uuid = sqlx::query_scalar(
        "SELECT r.order_id FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id
        JOIN manufacturing_partner_offers f ON f.id=a.offer_id
        WHERE a.id=$1 AND ($2::uuid IS NULL OR (f.partner_id=$2 AND a.channel='portal'))",
    )
    .bind(id)
    .bind(partner)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)?;
    let paid: bool = sqlx::query_scalar(
        "SELECT status IN ('paid','fulfilled') AND (total_cents=0 OR total_cents>(SELECT coalesce(sum(amount_cents),0)
            FROM commerce_refunds WHERE order_id=$1 AND status='succeeded'))
        FROM commerce_orders WHERE id=$1 FOR UPDATE",
    )
    .bind(order)
    .fetch_one(&mut **tx)
    .await?;
    let assignment: Assignment = sqlx::query_as(
        "SELECT state,destination,production_started,allocation_released,progress_revision,estimated_completion,inspection_cycle FROM manufacturing_assignments WHERE id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let policy: Policy = sqlx::query_as("SELECT * FROM manufacturing_workflow FOR SHARE")
        .fetch_one(&mut **tx)
        .await?;
    if (!paid && input.state != "cancelled") || (portal && !policy.partner_progress) {
        return Err(CONFLICT);
    }
    let estimate = input
        .estimated_completion
        .or(assignment.estimated_completion);
    if input.confirm_unproduced
        && (portal || input.state != "cancelled" || !assignment.production_started)
    {
        return Err(CONFLICT);
    }
    if assignment.state == input.state
        && estimate == assignment.estimated_completion
        && (!input.confirm_unproduced || assignment.allocation_released)
    {
        return Ok(());
    }
    if (portal && input.revision.is_none())
        || input
            .revision
            .is_some_and(|revision| revision != assignment.progress_revision)
    {
        return Err(CONFLICT);
    }
    match input.estimated_completion {
        Some(date)
            if Some(date) != assignment.estimated_completion
                && (date <= Utc::now() || date > Utc::now() + chrono::Duration::days(365)) =>
        {
            return Err(bad());
        }
        _ => {}
    }
    let allowed: Vec<String> = sqlx::query_scalar("SELECT manufacturing_available_stages($1,$2)")
        .bind(&assignment.state)
        .bind(portal)
        .fetch_one(&mut **tx)
        .await?;
    let estimates_allowed = matches!(
        assignment.state.as_str(),
        "accepted"
            | "preparation"
            | "printing"
            | "post_processing"
            | "quality_check"
            | "rework"
            | "packaging"
    );
    let updates_estimate = assignment.state == input.state && estimates_allowed;
    let releases_cancellation = input.confirm_unproduced && assignment.state == "cancelled";
    if !(allowed.contains(&input.state) || updates_estimate || releases_cancellation)
        || (matches!(input.state.as_str(), "rejected" | "cancelled" | "rework") && note.is_empty())
    {
        return Err(CONFLICT);
    }
    if assignment.state == "ready"
        && assignment.destination == "direct"
        && input.state == "completed"
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Confirm delivery of all dispatched items before closing this assignment",
        ));
    }
    if assignment.state == "ready"
        && matches!(input.state.as_str(), "cancelled" | "completed")
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM manufacturing_shipments WHERE assignment_id=$1)",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Confirm delivery of all dispatched items before closing this assignment",
        ));
    }
    if policy.require_inspection
        && assignment.state == "quality_check"
        && input.state != assignment.state
        && input.state != "cancelled"
    {
        let decision: Option<String> = sqlx::query_scalar(
            "SELECT decision FROM manufacturing_inspections WHERE assignment_id=$1
             AND inspection_cycle=$2 AND source='staff' ORDER BY created_at DESC,id DESC LIMIT 1",
        )
        .bind(id)
        .bind(assignment.inspection_cycle)
        .fetch_optional(&mut **tx)
        .await?;
        let approved = match input.state.as_str() {
            "packaging" | "ready" => decision.as_deref() == Some("pass"),
            "rework" => decision.as_deref() == Some("rework"),
            _ => false,
        };
        if !approved {
            return Err(Error(
                StatusCode::CONFLICT,
                "Record the matching staff inspection result before advancing",
            ));
        }
    }
    if input.confirm_unproduced {
        let has_output: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM manufacturing_assignment_events WHERE assignment_id=$1 AND state='ready')
                 OR EXISTS(SELECT 1 FROM manufacturing_inspections WHERE assignment_id=$1 AND decision='pass')
                 OR EXISTS(SELECT 1 FROM manufacturing_shipments WHERE assignment_id=$1)",
        )
        .bind(id).fetch_one(&mut **tx).await?;
        if has_output {
            return Err(Error(
                StatusCode::CONFLICT,
                "Production or shipment records prevent releasing this allocation",
            ));
        }
        sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details)
            VALUES($1,'manufacturing.allocation.released',jsonb_build_object('assignment',$2::uuid,'reason',$3::text))")
            .bind(actor).bind(id).bind(&note).execute(&mut **tx).await?;
    }
    sqlx::query(
        "UPDATE manufacturing_assignments SET state=$2,estimated_completion=$3,
            allocation_released=allocation_released OR $4,
            production_started=production_started OR $2='printing',
            progress_revision=progress_revision+1,
            inspection_cycle=inspection_cycle+CASE WHEN state<>$2 AND $2='quality_check' THEN 1 ELSE 0 END,
            updated_at=now() WHERE id=$1",
    )
    .bind(id)
    .bind(&input.state)
    .bind(estimate)
    .bind(input.confirm_unproduced)
    .execute(&mut **tx)
    .await?;
    sqlx::query("INSERT INTO manufacturing_assignment_events(assignment_id,state,note,actor,estimated_completion)
        VALUES($1,$2,$3,$4,$5)")
        .bind(id).bind(input.state).bind(note).bind(actor).bind(estimate).execute(&mut **tx).await?;
    Ok(())
}

async fn portal_progress(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Progress>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, user).await?;
    record(&mut tx, assignment, user, Some(partner), input).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn policy(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, MANAGE_WORKFLOW).await?;
    let policy: Policy = sqlx::query_as("SELECT * FROM manufacturing_workflow")
        .fetch_one(&db)
        .await?;
    Ok(delivery::private(json!(policy)))
}

async fn save_policy(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Policy>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE_WORKFLOW).await?;
    let mut tx = db.begin().await?;
    let updated = sqlx::query(
        "UPDATE manufacturing_workflow SET revision=revision+1,preparation=$2,post_processing=$3,
            packaging=$4,partner_progress=$5,require_inspection=$6 WHERE revision=$1",
    )
    .bind(input.revision)
    .bind(input.preparation)
    .bind(input.post_processing)
    .bind(input.packaging)
    .bind(input.partner_progress)
    .bind(input.require_inspection)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Reload the updated manufacturing workflow",
        ));
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.workflow.update',$2::jsonb)")
        .bind(actor).bind(json!(input).to_string()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/workflow",
            get(policy).post(save_policy),
        )
        .route(
            "/api/manufacturing/partner/assignments/{assignment}/progress",
            post(portal_progress),
        )
}

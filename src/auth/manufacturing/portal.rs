use super::*;
use axum::extract::Query;

const MANAGE_PORTAL: &str = "manufacturing.portal.manage";
const NO_PORTAL: Error = Error(
    StatusCode::FORBIDDEN,
    "This account cannot access the printing partner portal",
);
type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

#[derive(Deserialize)]
struct Account {
    email: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct Reply {
    state: String,
    note: String,
}

async fn accounts(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, MANAGE_PORTAL).await?;
    let rows:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(jsonb_build_object('email',u.email,'enabled',a.enabled)
        ORDER BY u.email),'[]')::text FROM manufacturing_partner_accounts a JOIN users u ON u.id=a.user_id
        WHERE a.partner_id=$1").bind(partner).fetch_one(&db).await?;
    Ok(delivery::private(delivery::decode(&rows)?))
}

async fn save_account(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
    Json(input): Json<Account>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE_PORTAL).await?;
    let mut tx = db.begin().await?;
    let id:Uuid=sqlx::query_scalar("SELECT u.id FROM users u WHERE u.email=$1
        AND (NOT $2 OR (u.status='active' AND u.email_verified_at IS NOT NULL
         AND NOT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=u.id AND r.is_staff)))
        FOR UPDATE").bind(email(&input.email)?).bind(input.enabled).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let result=sqlx::query("INSERT INTO manufacturing_partner_accounts(user_id,partner_id,enabled,updated_by)
        SELECT $1,p.id,$3,$4 FROM manufacturing_partners p WHERE p.id=$2
        ON CONFLICT(user_id) DO UPDATE SET enabled=excluded.enabled,updated_by=excluded.updated_by,updated_at=now()
        WHERE manufacturing_partner_accounts.partner_id=excluded.partner_id")
        .bind(id).bind(partner).bind(input.enabled).bind(actor).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(&mut tx, actor, partner, "portal_account", id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn scope(tx: &mut Tx<'_>, user: Uuid) -> Result<Uuid> {
    sqlx::query_scalar("SELECT partner_id FROM manufacturing_partner_accounts WHERE user_id=$1 AND enabled FOR SHARE")
        .bind(user).fetch_optional(&mut **tx).await?.ok_or(NO_PORTAL)
}

async fn assignments(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = scope(&mut tx, user).await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(a ORDER BY issued_at DESC),'[]')::text FROM (
        SELECT a.id,a.state,a.destination,a.instruction,a.issued_at,a.quantity,
         a.estimated_completion,a.progress_revision AS revision,manufacturing_available_stages(a.state,true) AS next,
         (SELECT count(*) FROM manufacturing_assignment_messages m WHERE m.assignment_id=a.id AND m.side='staff'
            AND m.sequence>coalesce((SELECT through FROM manufacturing_message_reads rr WHERE rr.assignment_id=a.id AND rr.user_id=$2),0)) AS unread_messages,
         (SELECT partner_progress FROM manufacturing_workflow) AND a.state IN
            ('accepted','preparation','printing','post_processing','quality_check','rework','packaging') AS can_update_estimate,
         a.cost_snapshot->>'technology' AS technology,a.cost_snapshot->>'material' AS material,
         a.cost_snapshot->>'color' AS color,a.cost_snapshot->>'finish' AS finish,
         coalesce(a.share_approved_file AND v.geometry->>'coordinate_units'='mm' AND v.geometry->>'solid_volume' IS NOT NULL,false) AS stl_available,
         a.share_approved_file AND a.state IN ('accepted','preparation','printing','post_processing','quality_check','rework','packaging','ready') AS download
        FROM manufacturing_assignments a JOIN manufacturing_partner_offers f ON f.id=a.offer_id
        JOIN manufacturing_requests r ON r.id=a.request_id
        JOIN commerce_order_lines line ON line.id=r.order_line_id
        LEFT JOIN studio_versions v ON v.id=line.studio_version_id
        WHERE f.partner_id=$1 AND a.channel='portal'
        ORDER BY a.issued_at DESC LIMIT 100) a").bind(partner).bind(user).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn respond(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Reply>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let note = note_text(&input.note, 1000, input.state != "rejected")?;
    if !matches!(input.state.as_str(), "accepted" | "rejected") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let partner = scope(&mut tx, user).await?;
    let from: String = sqlx::query_scalar(
        "SELECT a.state FROM manufacturing_assignments a
        JOIN manufacturing_partner_offers f ON f.id=a.offer_id WHERE a.id=$1 AND f.partner_id=$2
        AND a.channel='portal' FOR UPDATE OF a",
    )
    .bind(assignment)
    .bind(partner)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    if input.state == from {
        return Ok(StatusCode::NO_CONTENT);
    }
    if from != "issued" {
        return Err(Error(
            StatusCode::CONFLICT,
            "This assignment no longer accepts a response",
        ));
    }
    sqlx::query("UPDATE manufacturing_assignments SET state=$2,updated_at=now(),progress_revision=progress_revision+1 WHERE id=$1")
        .bind(assignment)
        .bind(&input.state)
        .execute(&mut *tx)
        .await?;
    manual::add_event(&mut tx, assignment, &input.state, &note, user).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum FileFormat {
    #[default]
    Glb,
    Stl,
}

#[derive(Deserialize)]
pub(super) struct FileQuery {
    #[serde(default)]
    pub(super) format: FileFormat,
}

async fn file(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Query(query): Query<FileQuery>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = scope(&mut tx, user).await?;
    let (contents,units):(Vec<u8>,Option<String>)=sqlx::query_as("SELECT f.contents,v.geometry->>'coordinate_units' FROM manufacturing_assignments a
        JOIN manufacturing_partner_offers o ON o.id=a.offer_id
        JOIN manufacturing_requests r ON r.id=a.request_id JOIN commerce_order_lines l ON l.id=r.order_line_id
        JOIN commerce_orders sale ON sale.id=r.order_id
        JOIN studio_versions v ON v.id=l.studio_version_id JOIN studio_projects p ON p.id=v.project_id
        JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
        WHERE a.id=$1 AND o.partner_id=$2 AND a.channel='portal' AND a.share_approved_file
         AND a.state IN ('accepted','preparation','printing','post_processing','quality_check','rework','packaging','ready') AND l.origin='studio_model'
         AND sale.status='paid' AND (sale.total_cents=0 OR sale.total_cents>(SELECT coalesce(sum(amount_cents),0)
             FROM commerce_refunds WHERE order_id=sale.id AND status='succeeded'))
         AND p.state<>'deleted' AND f.kind IN ('uploaded','generated','design') AND f.mime='model/gltf-binary'
         AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
        FOR SHARE OF a,p").bind(assignment).bind(partner).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let file = attachment(contents, units.as_deref(), query.format).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.portal.download',
        jsonb_build_object('assignment',$2::uuid,'partner',$3::uuid))")
        .bind(user).bind(assignment).bind(partner).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(file)
}

pub(super) async fn attachment(
    contents: Vec<u8>,
    units: Option<&str>,
    format: FileFormat,
) -> Result<Response> {
    let (mime, disposition, contents) = match format {
        FileFormat::Glb => (
            "model/gltf-binary",
            "attachment; filename=approved-model.glb",
            contents,
        ),
        FileFormat::Stl if units == Some("mm") => {
            let stl =
                tokio::task::spawn_blocking(move || studio::geometry::binary_stl_in_mm(&contents))
                    .await
                    .map_err(|_| {
                        Error(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "The STL export is unavailable",
                        )
                    })??;
            (
                "model/stl",
                "attachment; filename=approved-model-mm.stl",
                stl,
            )
        }
        FileFormat::Stl => {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "STL export requires an approved model dimensioned in millimetres",
            ));
        }
    };
    Ok((
        [
            ("content-type", mime),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
            ("content-disposition", disposition),
        ],
        contents,
    )
        .into_response())
}

async fn alerts(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = scope(&mut tx, user).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(n) ORDER BY created_at DESC,id),'[]')::text FROM (
            SELECT n.id,n.body,n.created_at,n.read_at FROM studio_notifications n
            JOIN manufacturing_assignments a ON a.id=n.assignment_id
            JOIN manufacturing_partner_offers o ON o.id=a.offer_id
            WHERE n.user_id=$1 AND n.audience='partner' AND o.partner_id=$2
            ORDER BY n.created_at DESC,n.id LIMIT 50
        ) n",
    )
    .bind(user)
    .bind(partner)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn read_alert(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = scope(&mut tx, user).await?;
    sqlx::query(
        "UPDATE studio_notifications n SET read_at=coalesce(read_at,now())
         FROM manufacturing_assignments a JOIN manufacturing_partner_offers o ON o.id=a.offer_id
         WHERE n.id=$1 AND n.user_id=$2 AND n.audience='partner' AND n.assignment_id=a.id AND o.partner_id=$3",
    )
    .bind(id).bind(user).bind(partner).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/partners/{partner}/accounts",
            get(accounts).post(save_account),
        )
        .route("/api/manufacturing/partner/notifications", get(alerts))
        .route(
            "/api/manufacturing/partner/notifications/{id}/read",
            post(read_alert),
        )
        .route("/api/manufacturing/partner/assignments", get(assignments))
        .route(
            "/api/manufacturing/partner/assignments/{assignment}",
            post(respond),
        )
        .route(
            "/api/manufacturing/partner/assignments/{assignment}/file",
            post(file),
        )
}

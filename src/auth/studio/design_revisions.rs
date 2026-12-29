use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query},
    routing::put,
};
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) const DESIGNER: &str = "studio.design.assigned";

const REVISION_FIELDS: &str = "SELECT coalesce(jsonb_agg(t ORDER BY t.number DESC),'[]')::text FROM (
    SELECT d.id,d.number,d.version_id,d.note,d.final_candidate,d.created_at,a.decision,a.feedback,a.decided_at,
        (SELECT decision FROM studio_reviews WHERE version_id=d.version_id ORDER BY id DESC LIMIT 1) AS model_review
    FROM studio_design_revisions d LEFT JOIN studio_design_revision_decisions a ON a.revision_id=d.id
    WHERE d.request_id=$1 ORDER BY d.number DESC LIMIT 50) t";

#[derive(sqlx::FromRow)]
struct Engagement {
    project_id: Uuid,
    user_id: Uuid,
    assigned_to: Option<Uuid>,
}

async fn engagement(tx: &mut Tx<'_>, request: Uuid, user: Option<Uuid>) -> Result<Engagement> {
    sqlx::query_as(
        "SELECT r.project_id,p.user_id,r.assigned_to FROM studio_service_requests r
         JOIN studio_projects p ON p.id=r.project_id WHERE r.id=$1 AND r.kind='professional'
         AND r.state<>'declined' AND p.state='draft' AND ($2::uuid IS NULL OR p.user_id=$2)
         FOR UPDATE OF r,p",
    )
    .bind(request)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

async fn latest(tx: &mut Tx<'_>, request: Uuid) -> Result<Option<(Uuid, i32)>> {
    Ok(sqlx::query_as("SELECT id,number FROM studio_design_revisions WHERE request_id=$1 ORDER BY number DESC LIMIT 1")
        .bind(request).fetch_optional(&mut **tx).await?)
}

async fn revisions(db: &PgPool, request: Uuid, user: Option<Uuid>) -> Result<Response> {
    let visible:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         WHERE r.id=$1 AND r.kind='professional' AND p.state<>'deleted' AND ($2::uuid IS NULL OR p.user_id=$2))",
    ).bind(request).bind(user).fetch_one(db).await?;
    if !visible {
        return Err(MISSING);
    }
    let raw: String = sqlx::query_scalar(REVISION_FIELDS)
        .bind(request)
        .fetch_one(db)
        .await?;
    let completion: Option<String> = sqlx::query_scalar(
        "SELECT jsonb_build_object('revision',c.revision_id,'completed_at',c.completed_at,
            'version',r.version_id,'manufacturing_request',c.manufacturing_request_id)::text
            FROM studio_design_completions c JOIN studio_design_revisions r ON r.id=c.revision_id
            WHERE c.request_id=$1",
    )
    .bind(request)
    .fetch_optional(db)
    .await?;
    Ok(private(
        json!({"revisions":parse(&raw)?,"completion":completion.as_deref().map(parse).transpose()?,"allowance":revision_allowances::overview(db,request).await?,"digital_conversion":professional_digital::status(db,request).await?}),
    ))
}

async fn customer_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> Result<Response> {
    revisions(&db, request, Some(owner(&db, &h).await?)).await
}

async fn staff_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    revisions(&db, request, None).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    previous: Option<Uuid>,
    version: Uuid,
    note: String,
    final_candidate: bool,
}

async fn publish(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<Publish>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    let note = addresses::clean(&input.note, 1200, false)?;
    let mut tx = db.begin().await?;
    let e = engagement(&mut tx, request, None).await?;
    if e.assigned_to.is_none() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Assign a designer before sharing a revision",
        ));
    }
    let number = next_number(&mut tx, request, input.previous).await?;
    let geometry:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM studio_versions v JOIN studio_files f ON f.project_id=v.project_id AND f.id=v.file_id
            WHERE v.project_id=$1 AND v.id=$2 AND v.geometry IS NOT NULL AND f.mime='model/gltf-binary')",
    ).bind(e.project_id).bind(input.version).fetch_one(&mut *tx).await?;
    if !geometry {
        return Err(MISSING);
    }
    if input.final_candidate {
        processing::approved_version(&mut tx, e.project_id, input.version).await?;
    }
    let result = record_revision(
        &mut tx,
        request,
        &e,
        actor,
        number,
        Publish { note, ..input },
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

async fn next_number(tx: &mut Tx<'_>, request: Uuid, expected: Option<Uuid>) -> Result<i32> {
    let previous = latest(tx, request).await?;
    if previous.map(|(id, _)| id) != expected {
        return Err(CHANGED);
    }
    let completed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM studio_design_completions WHERE request_id=$1)
        OR EXISTS(SELECT 1 FROM studio_design_revisions r JOIN studio_design_revision_decisions d ON d.revision_id=r.id
             WHERE r.request_id=$1 AND r.final_candidate AND d.decision='approved')")
        .bind(request).fetch_one(&mut **tx).await?;
    if completed {
        return Err(CHANGED);
    }
    let number = previous.map_or(1, |(_, number)| number + 1);
    if number > 50 {
        return Err(Error(
            StatusCode::CONFLICT,
            "The professional request reached its revision limit",
        ));
    }
    revision_allowances::require_slot(tx, request, number).await?;
    Ok(number)
}

async fn record_revision(
    tx: &mut Tx<'_>,
    request: Uuid,
    e: &Engagement,
    actor: Uuid,
    number: i32,
    input: Publish,
) -> Result<Response> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO studio_design_revisions(id,request_id,project_id,version_id,number,note,final_candidate,published_by)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(id).bind(request).bind(e.project_id).bind(input.version).bind(number).bind(input.note)
        .bind(input.final_candidate).bind(actor).execute(&mut **tx).await?;
    audit(
        tx,
        actor,
        "studio.design.revision",
        json!({"request":request,"revision":id,"version":input.version}),
    )
    .await?;
    notify(
        tx,
        e.user_id,
        e.project_id,
        "design_revision",
        &format!("design-revision:{id}"),
        "A professional design revision is ready to preview.",
    )
    .await?;
    Ok(private(json!({"id":id,"number":number})))
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((request, revision)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let bytes:Vec<u8>=sqlx::query_scalar(
        "SELECT f.contents FROM studio_design_revisions d
         JOIN studio_service_requests r ON r.id=d.request_id
         JOIN studio_projects p ON p.id=d.project_id
         JOIN studio_versions v ON v.id=d.version_id AND v.project_id=p.id
         JOIN studio_files f ON f.id=v.file_id AND f.project_id=p.id
         WHERE r.id=$1 AND d.id=$2 AND p.user_id=$3 AND p.state<>'deleted' AND f.mime='model/gltf-binary'",
    ).bind(request).bind(revision).bind(user).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok((
        [
            ("cache-control", "private, no-store"),
            ("content-type", "model/gltf-binary"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feedback {
    decision: String,
    feedback: String,
}

async fn decide(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((request, revision)): Path<(Uuid, Uuid)>,
    Json(input): Json<Feedback>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !matches!(input.decision.as_str(), "approved" | "changes" | "rejected") {
        return Err(bad());
    }
    let feedback = addresses::clean(&input.feedback, 1200, input.decision == "approved")?;
    let mut tx = db.begin().await?;
    let e = engagement(&mut tx, request, Some(user)).await?;
    if latest(&mut tx, request).await?.map(|(id, _)| id) != Some(revision) {
        return Err(CHANGED);
    }
    let (version,final_candidate):(Uuid,bool)=sqlx::query_as(
        "SELECT version_id,final_candidate FROM studio_design_revisions WHERE id=$1 AND request_id=$2",
    ).bind(revision).bind(request).fetch_one(&mut *tx).await?;
    if final_candidate && input.decision == "approved" {
        processing::approved_version(&mut tx, e.project_id, version).await?;
    }
    let changed = sqlx::query(
        "INSERT INTO studio_design_revision_decisions(revision_id,actor,decision,feedback)
         VALUES($1,$2,$3,$4) ON CONFLICT(revision_id) DO NOTHING",
    )
    .bind(revision)
    .bind(user)
    .bind(&input.decision)
    .bind(feedback)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    let (event, message) = match input.decision.as_str() {
        "approved" => (
            "design_revision_approved",
            "Your revision approval has been recorded.",
        ),
        "rejected" => (
            "design_revision_rejected",
            "Your revision rejection has been recorded.",
        ),
        _ => (
            "design_revision_feedback",
            "Your requested changes have been recorded.",
        ),
    };
    notify(
        &mut tx,
        user,
        e.project_id,
        event,
        &format!("design-feedback:{revision}"),
        message,
    )
    .await?;
    audit(
        &mut tx,
        user,
        "studio.design.feedback",
        json!({"revision":revision,"decision":input.decision}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    revision: Uuid,
}

async fn complete(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<Finish>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    let mut tx = db.begin().await?;
    let e = engagement(&mut tx, request, None).await?;
    if latest(&mut tx, request).await?.map(|(id, _)| id) != Some(input.revision) {
        return Err(CHANGED);
    }
    let version:Uuid=sqlx::query_scalar(
        "SELECT r.version_id FROM studio_design_revisions r JOIN studio_design_revision_decisions d ON d.revision_id=r.id
         WHERE r.request_id=$1 AND r.id=$2 AND r.final_candidate AND d.decision='approved'",
    ).bind(request).bind(input.revision).fetch_optional(&mut *tx).await?.ok_or(CHANGED)?;
    processing::approved_version(&mut tx, e.project_id, version).await?;
    let inserted=sqlx::query(
        "INSERT INTO studio_design_completions(request_id,revision_id,completed_by) VALUES($1,$2,$3)
         ON CONFLICT(request_id) DO NOTHING",
    ).bind(request).bind(input.revision).bind(actor).execute(&mut *tx).await?;
    if inserted.rows_affected() == 1 {
        audit(
            &mut tx,
            actor,
            "studio.design.complete",
            json!({"request":request,"revision":input.revision,"version":version}),
        )
        .await?;
        notify(
            &mut tx,
            e.user_id,
            e.project_id,
            "design_completed",
            &format!("design-completed:{request}"),
            "Your approved professional design is complete.",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn manufacture(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let e = engagement(&mut tx, request, Some(user)).await?;
    let (version,saved,previous):(Uuid,String,Option<Uuid>)=sqlx::query_as(
        "SELECT r.version_id,coalesce(v.snapshot->'specification',v.snapshot)::text,c.manufacturing_request_id
         FROM studio_design_completions c JOIN studio_design_revisions r ON r.id=c.revision_id
         JOIN studio_versions v ON v.id=r.version_id AND v.project_id=r.project_id
         WHERE c.request_id=$1 FOR UPDATE OF c",
    ).bind(request).fetch_optional(&mut *tx).await?.ok_or(CHANGED)?;
    if let Some(id) = previous {
        return Ok(private(json!({"id":id})));
    }
    if !sqlx::query_scalar::<_, bool>("SELECT enabled FROM studio_settings")
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(UNAVAILABLE);
    }
    processing::approved_version(&mut tx, e.project_id, version).await?;
    let mut specification = parse(&saved)?;
    if let Some(options) = materials::selection(&mut tx, e.project_id, version).await? {
        specification["material"] = options["material"].clone();
        specification["primary_color"] = options["colors"][0]["label"].clone();
        specification["surface_finish"] = options["finish"]["label"].clone();
        specification["manufacturing_options"] = options;
    }
    specification["professional_source"] = json!(request);
    let id = Uuid::new_v4();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO studio_service_requests(id,project_id,kind,version_id,specification)
         VALUES($1,$2,'manufacturing',$3,$4::jsonb)
         ON CONFLICT(project_id,kind) WHERE state IN ('requested','assigned','quoted','changes')
         DO NOTHING RETURNING id",
    )
    .bind(id)
    .bind(e.project_id)
    .bind(version)
    .bind(encode(&specification)?)
    .fetch_optional(&mut *tx)
    .await?;
    let id = inserted.ok_or(Error(
        StatusCode::CONFLICT,
        "This project already has an open manufacturing request",
    ))?;
    sqlx::query(
        "UPDATE studio_design_completions SET manufacturing_request_id=$2 WHERE request_id=$1",
    )
    .bind(request)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        user,
        "studio.design.manufacture",
        json!({"request":request,"manufacturing_request":id,"version":version}),
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"id":id})))
}

#[derive(Deserialize)]
struct AssignmentPage {
    page: Option<i32>,
}

async fn assigned_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(query): Query<AssignmentPage>,
) -> Result<Response> {
    let actor = staff::permission(&db, &h, DESIGNER).await?;
    let page = query.page.unwrap_or(1);
    if !(1..=100).contains(&page) {
        return Err(bad());
    }
    let rows: Value = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(t),'[]') FROM (
            SELECT r.id,r.state,p.title,c.request_id IS NOT NULL AS completed
            FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
            LEFT JOIN studio_design_completions c ON c.request_id=r.id
            WHERE r.assigned_to=$1 AND r.kind='professional' AND r.state<>'declined' AND p.state='draft'
            ORDER BY r.created_at DESC,r.id LIMIT 26 OFFSET $2) t",
    ).bind(actor).bind((page-1)*25).fetch_one(&db).await?;
    let mut items = rows.as_array().cloned().ok_or(UNAVAILABLE)?;
    let more = items.len() > 25;
    items.truncate(25);
    Ok(private(json!({"items":items,"has_more":more&&page<100})))
}

#[derive(sqlx::FromRow)]
struct Assigned {
    project_id: Uuid,
    user_id: Uuid,
    assignment_token: Uuid,
    designer_source_version_id: Option<Uuid>,
    specification: Value,
    title: String,
    state: String,
    completed: bool,
}

async fn assigned(tx: &mut Tx<'_>, actor: Uuid, request: Uuid) -> Result<Assigned> {
    sqlx::query_as(
        "SELECT r.project_id,p.user_id,r.assignment_token,r.designer_source_version_id,r.specification,p.title,r.state,
            EXISTS(SELECT 1 FROM studio_design_completions WHERE request_id=r.id) AS completed
         FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         WHERE r.id=$1 AND r.assigned_to=$2 AND r.kind='professional' AND r.state<>'declined' AND p.state='draft'
         FOR UPDATE OF r,p",
    ).bind(request).bind(actor).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

async fn assigned_detail(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> Result<Response> {
    let actor = staff::permission(&db, &h, DESIGNER).await?;
    let mut tx = db.begin().await?;
    let a = assigned(&mut tx, actor, request).await?;
    let raw: String = sqlx::query_scalar(REVISION_FIELDS)
        .bind(request)
        .fetch_one(&mut *tx)
        .await?;
    let allowance = revision_allowances::balance(&mut *tx, request).await?;
    tx.commit().await?;
    Ok(private(
        json!({"title":a.title,"state":a.state,"assignment_token":a.assignment_token,
        "requirements":spec::designer_requirements(&a.specification),"revisions":parse(&raw)?,"completed":a.completed,
        "allowance":allowance,"has_reference":a.specification["professional_reference_id"].is_string(),
        "has_source":a.designer_source_version_id.is_some()}),
    ))
}

async fn assigned_asset(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((request, asset)): Path<(Uuid, String)>,
) -> Result<Response> {
    let actor = staff::permission(&db, &h, DESIGNER).await?;
    let (name,mime,contents):(String,String,Vec<u8>) = sqlx::query_as(
        "SELECT f.name,f.mime,f.contents
         FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         JOIN studio_files f ON f.project_id=p.id
         WHERE r.id=$1 AND r.assigned_to=$2 AND r.kind='professional' AND r.state<>'declined' AND p.state='draft'
         AND (
             ($3='reference' AND f.kind='reference' AND f.id::text=r.specification->>'professional_reference_id')
             OR (f.mime='model/gltf-binary' AND EXISTS(
                 SELECT 1 FROM studio_versions v WHERE v.project_id=p.id AND v.file_id=f.id
                 AND (($3='source' AND v.id=r.designer_source_version_id)
                      OR EXISTS(SELECT 1 FROM studio_design_revisions d
                                WHERE d.request_id=r.id AND d.id::text=$3 AND d.version_id=v.id))
             ))
         )",
    ).bind(request).bind(actor).bind(asset).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok((
        [
            ("cache-control", "private, no-store".to_owned()),
            ("content-type", mime),
            (
                "content-disposition",
                format!("attachment; filename=\"{name}\""),
            ),
            ("x-content-type-options", "nosniff".to_owned()),
        ],
        contents,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignerUpload {
    assignment_token: Uuid,
    previous: Option<Uuid>,
    final_candidate: bool,
}

async fn assigned_upload(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Query(input): Query<DesignerUpload>,
    bytes: Bytes,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, DESIGNER).await?;
    let encoded = h
        .get("x-revision-note")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 1600)
        .ok_or_else(bad)?;
    let decoded = STANDARD.decode(encoded).map_err(|_| bad())?;
    let note = addresses::clean(
        std::str::from_utf8(&decoded).map_err(|_| bad())?,
        1200,
        false,
    )?;
    let user:Uuid = sqlx::query_scalar(
        "SELECT p.user_id FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         WHERE r.id=$1 AND r.assigned_to=$2 AND r.kind='professional' AND r.state<>'declined' AND p.state='draft'",
    ).bind(request).bind(actor).fetch_optional(&db).await?.ok_or(MISSING)?;
    let (file, geometry) = files::decode_upload(&h, bytes, true).await?;
    let geometry = geometry.ok_or_else(bad)?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let a = assigned(&mut tx, actor, request).await?;
    if a.assignment_token != input.assignment_token {
        return Err(CHANGED);
    }
    let number = next_number(&mut tx, request, input.previous).await?;
    let parent: Option<Uuid> = if let Some(previous) = input.previous {
        Some(
            sqlx::query_scalar(
                "SELECT version_id FROM studio_design_revisions WHERE id=$1 AND request_id=$2",
            )
            .bind(previous)
            .bind(request)
            .fetch_one(&mut *tx)
            .await?,
        )
    } else {
        a.designer_source_version_id
    };
    let id = Uuid::new_v4();
    files::store(&mut tx, a.project_id, id, "design", file).await?;
    let version = files::detached_version(
        &mut tx,
        a.project_id,
        parent,
        id,
        None,
        json!({"specification":a.specification,"operation":"professional_revision"}),
        &geometry,
    )
    .await?;
    let e = Engagement {
        project_id: a.project_id,
        user_id: a.user_id,
        assigned_to: Some(actor),
    };
    let publish = Publish {
        previous: input.previous,
        version,
        note,
        final_candidate: input.final_candidate,
    };
    let result = record_revision(&mut tx, request, &e, actor, number, publish).await?;
    tx.commit().await?;
    Ok(result)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/designer/assignments", get(assigned_list))
        .route(
            "/api/studio/designer/assignments/{id}",
            get(assigned_detail),
        )
        .route(
            "/api/studio/designer/assignments/{id}/assets/{asset}",
            get(assigned_asset),
        )
        .route(
            "/api/studio/designer/assignments/{id}/revisions",
            put(assigned_upload).layer(DefaultBodyLimit::max(files::MAX_MODEL)),
        )
        .route(
            "/api/studio/services/{id}/design-revisions",
            get(customer_list),
        )
        .route(
            "/api/studio/services/{id}/design-revisions/{revision}/preview",
            get(preview),
        )
        .route(
            "/api/studio/services/{id}/design-revisions/{revision}/decision",
            post(decide),
        )
        .route(
            "/api/studio/services/{id}/design-manufacturing",
            post(manufacture),
        )
        .route(
            "/api/admin/studio/services/{id}/design-revisions",
            get(staff_list).post(publish),
        )
        .route(
            "/api/admin/studio/services/{id}/design-completion",
            post(complete),
        )
}

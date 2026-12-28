use super::*;
use axum::extract::Path;

const REVISION_FIELDS: &str = "SELECT coalesce(jsonb_agg(t ORDER BY t.number DESC),'[]')::text FROM (
    SELECT d.id,d.number,d.version_id,d.note,d.final_candidate,d.created_at,a.decision,a.feedback,a.decided_at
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
        json!({"revisions":parse(&raw)?,"completion":completion.as_deref().map(parse).transpose()?}),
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
    let previous = latest(&mut tx, request).await?;
    if previous.map(|(id, _)| id) != input.previous {
        return Err(CHANGED);
    }
    let completed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM studio_design_completions WHERE request_id=$1)
        OR EXISTS(SELECT 1 FROM studio_design_revisions r JOIN studio_design_revision_decisions d ON d.revision_id=r.id
             WHERE r.request_id=$1 AND r.final_candidate AND d.decision='approved')")
        .bind(request).fetch_one(&mut *tx).await?;
    if completed {
        return Err(CHANGED);
    }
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
    let number = previous.map_or(1, |(_, number)| number + 1);
    if number > 50 {
        return Err(Error(
            StatusCode::CONFLICT,
            "The professional request reached its revision limit",
        ));
    }
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO studio_design_revisions(id,request_id,project_id,version_id,number,note,final_candidate,published_by)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(id).bind(request).bind(e.project_id).bind(input.version).bind(number).bind(note)
        .bind(input.final_candidate).bind(actor).execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.design.revision",
        json!({"request":request,"revision":id,"version":input.version}),
    )
    .await?;
    notify(
        &mut tx,
        e.user_id,
        e.project_id,
        "design_revision",
        &format!("design-revision:{id}"),
        "A professional design revision is ready to preview.",
    )
    .await?;
    tx.commit().await?;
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

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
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

use super::*;
use axum::extract::Path;
use sqlx::FromRow;

mod engine;

async fn settings(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    let profiles: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(p ORDER BY p.name,p.id),'[]')::text
         FROM (SELECT id,name,revision,enabled,parameters FROM studio_slicer_profiles) p",
    )
    .fetch_one(&db)
    .await?;
    Ok(private(
        json!({"available":engine::executable().is_ok(),"profiles":parse(&profiles)?}),
    ))
}

#[derive(Deserialize)]
struct ProfileRequest {
    id: Uuid,
    revision: i32,
    name: String,
    enabled: bool,
    parameters: engine::Profile,
}

async fn save_profile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<ProfileRequest>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    input.parameters.validate()?;
    let name = clean(&input.name, 80, false)?;
    if input.revision < 0 {
        return Err(bad());
    }
    let parameters = encode(&input.parameters)?;
    let mut tx = db.begin().await?;
    let updated: Option<i32> = if input.revision == 0 {
        sqlx::query_scalar(
            "INSERT INTO studio_slicer_profiles(id,name,enabled,parameters,actor) VALUES($1,$2,$3,$4::jsonb,$5)
             ON CONFLICT(id) DO NOTHING RETURNING revision",
        ).bind(input.id).bind(name).bind(input.enabled).bind(parameters).bind(actor)
            .fetch_optional(&mut *tx).await?
    } else {
        sqlx::query_scalar(
            "UPDATE studio_slicer_profiles SET name=$2,enabled=$3,parameters=$4::jsonb,actor=$5,revision=revision+1
             WHERE id=$1 AND revision=$6 RETURNING revision",
        ).bind(input.id).bind(name).bind(input.enabled).bind(parameters).bind(actor).bind(input.revision)
            .fetch_optional(&mut *tx).await?
    };
    let revision = updated.ok_or(CHANGED)?;
    audit(
        &mut tx,
        actor,
        "studio.slicer.profile",
        json!({"id":input.id,"revision":revision,
        "name":name,"enabled":input.enabled,"parameters":input.parameters}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Request {
    id: Uuid,
    profile: Uuid,
    profile_revision: i32,
}

async fn queue(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
    Json(input): Json<Request>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    engine::executable()?;
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let prior: Option<(Uuid,Uuid,Uuid,i32)> = sqlx::query_as(
        "SELECT project_id,version_id,profile_id,profile_revision FROM studio_slice_jobs WHERE id=$1",
    ).bind(input.id).fetch_optional(&mut *tx).await?;
    if let Some(prior) = prior {
        if prior != (project, version, input.profile, input.profile_revision) {
            return Err(CHANGED);
        }
        return Ok(private(json!({"id":input.id})));
    }
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM studio_projects WHERE id=$1 AND state<>'deleted' FOR UPDATE",
    )
    .bind(project)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let source: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM studio_versions v
         JOIN studio_projects p ON p.id=v.project_id
         JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
         WHERE v.id=$1 AND p.id=$2 AND p.state<>'deleted' AND f.mime='model/gltf-binary'
           AND v.geometry->>'coordinate_units'='mm' AND v.geometry->>'solid_volume' IS NOT NULL
           AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved')",
    ).bind(version).bind(project).fetch_one(&mut *tx).await?;
    if !source {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose an approved closed model measured in millimetres",
        ));
    }
    let room: bool = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM studio_slice_jobs WHERE status IN ('queued','running'))<12
            AND NOT EXISTS(SELECT 1 FROM studio_slice_jobs WHERE version_id=$1 AND status IN ('queued','running'))",
    ).bind(version).fetch_one(&mut *tx).await?;
    if !room {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "The slicing queue or version is busy",
        ));
    }
    let queued = sqlx::query(
        "INSERT INTO studio_slice_jobs(id,project_id,version_id,profile_id,profile_revision,profile_name,profile_parameters,actor)
         SELECT $1,$2,$3,p.id,p.revision,p.name,p.parameters,$6
         FROM studio_slicer_profiles p WHERE p.id=$4 AND p.revision=$5 AND p.enabled",
    ).bind(input.id).bind(project).bind(version).bind(input.profile).bind(input.profile_revision)
        .bind(actor).execute(&mut *tx).await?;
    if queued.rows_affected() != 1 {
        return Err(CHANGED);
    }
    audit(
        &mut tx,
        actor,
        "studio.slicer.request",
        json!({"job":input.id,"version":version,"profile":input.profile}),
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"id":input.id})))
}

async fn history(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    let row: String = sqlx::query_scalar(
        "SELECT coalesce((SELECT jsonb_agg(r ORDER BY r.created_at DESC,r.id) FROM (
                SELECT id,version_id,profile_name,profile_revision,status,seconds,material_mg,created_at
                FROM studio_slice_jobs WHERE project_id=p.id ORDER BY created_at DESC,id LIMIT 40
            ) r),'[]')::text
         FROM studio_projects p WHERE p.id=$1 AND p.state<>'deleted'",
    ).bind(project).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok(private(parse(&row)?))
}

#[derive(FromRow)]
struct Work {
    id: Uuid,
    version_id: Uuid,
    project_id: Uuid,
    profile_parameters: String,
}

async fn claim(db: &PgPool) -> Result<Option<Work>> {
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    sqlx::query(
        "UPDATE studio_slice_jobs SET status='failed',finished_at=now()
        WHERE status='running' AND started_at<now()-interval '2 minutes'",
    )
    .execute(&mut *tx)
    .await?;
    let job = sqlx::query_as(
        "UPDATE studio_slice_jobs j SET status='running',started_at=now() FROM (
            SELECT q.id FROM studio_slice_jobs q WHERE q.status='queued'
              AND NOT EXISTS(SELECT 1 FROM studio_slice_jobs WHERE status='running')
            ORDER BY q.created_at,q.id LIMIT 1 FOR UPDATE SKIP LOCKED
         ) q WHERE j.id=q.id
         RETURNING j.id,j.version_id,j.project_id,j.profile_parameters::text",
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(job)
}

async fn estimate(db: &PgPool, work: &Work, binary: &std::path::Path) -> Result<engine::Estimate> {
    let model:Vec<u8>=sqlx::query_scalar(
        "SELECT f.contents FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
          JOIN studio_projects p ON p.id=v.project_id
          WHERE v.id=$1 AND v.project_id=$2 AND p.state<>'deleted' AND f.mime='model/gltf-binary'
            AND v.geometry->>'coordinate_units'='mm'
            AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'",
    ).bind(work.version_id).bind(work.project_id).fetch_optional(db).await?.ok_or(MISSING)?;
    let profile = serde_json::from_str(&work.profile_parameters).map_err(|_| UNAVAILABLE)?;
    engine::estimate(binary, model, profile).await
}

async fn tick(db: &PgPool, binary: &std::path::Path) -> Result<()> {
    let Some(work) = claim(db).await? else {
        return Ok(());
    };
    let (seconds, weight) = estimate(db, &work, binary)
        .await
        .map_or((None, None), |report| {
            (Some(report.seconds), Some(report.material_mg))
        });
    sqlx::query(
        "UPDATE studio_slice_jobs j SET (status,finished_at,seconds,material_mg)=(
              CASE WHEN result.valid THEN 'complete' ELSE 'failed' END,now(),
              CASE WHEN result.valid THEN $2 END,CASE WHEN result.valid THEN $3 END)
          FROM (SELECT $2::int IS NOT NULL AND p.state<>'deleted'
                AND (SELECT decision FROM studio_reviews WHERE version_id=q.version_id ORDER BY id DESC LIMIT 1)='approved'
                 AS valid FROM studio_slice_jobs q JOIN studio_projects p ON p.id=q.project_id WHERE q.id=$1) result
          WHERE j.id=$1 AND j.status='running'",
    ).bind(work.id).bind(seconds).bind(weight).execute(db).await?;
    Ok(())
}

pub(super) async fn worker(db: PgPool) {
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(3));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        if let Ok(binary) = engine::executable()
            && let Err(error) = tick(&db, &binary).await
        {
            eprintln!("Studio slicer queue failed: {error:?}");
        }
    }
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/studio/slicer", get(settings).post(save_profile))
        .route("/api/admin/studio/projects/{project}/slices", get(history))
        .route(
            "/api/admin/studio/projects/{project}/versions/{version}/slices",
            post(queue),
        )
}

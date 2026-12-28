use super::*;
use axum::extract::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rights {
    rights_confirmed: bool,
}

#[derive(sqlx::FromRow)]
struct FinalDesign {
    project: Uuid,
    customer: Uuid,
    version: Uuid,
}

async fn final_design(
    tx: &mut Tx<'_>,
    request: Uuid,
    customer: Option<Uuid>,
) -> Result<FinalDesign> {
    sqlx::query_as(
        "SELECT p.id AS project,p.user_id AS customer,r.version_id AS version
         FROM studio_design_completions c JOIN studio_design_revisions r ON r.id=c.revision_id
         JOIN studio_projects p ON p.id=r.project_id
         WHERE c.request_id=$1 AND p.state='draft' AND ($2::uuid IS NULL OR p.user_id=$2)
         FOR UPDATE OF p,c",
    )
    .bind(request)
    .bind(customer)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

pub(super) async fn status(db: &PgPool, request: Uuid) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_build_object('version',version_id,'requested_at',requested_at,'approved_at',approved_at)
         FROM studio_professional_digital_conversions WHERE request_id=$1",
    ).bind(request).fetch_optional(db).await?)
}

async fn request_conversion(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<Rights>,
) -> Result<StatusCode> {
    origin(&h)?;
    let customer = owner(&db, &h).await?;
    if !input.rights_confirmed {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let design = final_design(&mut tx, request, Some(customer)).await?;
    processing::approved_version(&mut tx, design.project, design.version).await?;
    let inserted = sqlx::query(
        "INSERT INTO studio_professional_digital_conversions(request_id,version_id,requested_by)
        VALUES($1,$2,$3) ON CONFLICT(request_id) DO NOTHING",
    )
    .bind(request)
    .bind(design.version)
    .bind(customer)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 1 {
        audit(
            &mut tx,
            customer,
            "studio.design.digital_request",
            json!({"request":request,"version":design.version,"rights_confirmed":true}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn approve(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<Rights>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    staff::permission(&db, &h, "studio.review").await?;
    if !input.rights_confirmed {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let customer: Uuid = sqlx::query_scalar(
        "SELECT requested_by FROM studio_professional_digital_conversions WHERE request_id=$1",
    )
    .bind(request)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    cart::lock_account(&mut tx, customer).await?;
    let design = final_design(&mut tx, request, Some(customer)).await?;
    let approved: bool = sqlx::query_scalar(
        "SELECT approved_by IS NOT NULL FROM studio_professional_digital_conversions
         WHERE request_id=$1 AND version_id=$2 FOR UPDATE",
    )
    .bind(request)
    .bind(design.version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(CHANGED)?;
    if approved {
        return Ok(StatusCode::NO_CONTENT);
    }
    processing::approved_version(&mut tx, design.project, design.version).await?;
    let configured: bool=sqlx::query_scalar(
        "SELECT enabled AND btrim(license_terms)<>'' FROM studio_digital_policies WHERE version_id=$1 FOR UPDATE",
    ).bind(design.version).fetch_optional(&mut *tx).await?.unwrap_or(false);
    if !configured {
        return Err(Error(
            StatusCode::CONFLICT,
            "Save an enabled digital policy and license terms for the approved final version.",
        ));
    }
    let contents:Vec<u8>=sqlx::query_scalar(
        "SELECT f.contents FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
         WHERE v.id=$1 AND v.project_id=$2 AND f.mime='model/gltf-binary'",
    ).bind(design.version).bind(design.project).fetch_one(&mut *tx).await?;
    let artifact = Uuid::new_v4();
    files::store(
        &mut tx,
        design.project,
        artifact,
        "digital_deliverable",
        files::File {
            name: "approved-design.glb".into(),
            mime: "model/gltf-binary".into(),
            contents,
        },
    )
    .await?;
    sqlx::query("UPDATE studio_professional_digital_conversions SET approved_by=$2,approved_at=now(),artifact_id=$3 WHERE request_id=$1")
        .bind(request).bind(actor).bind(artifact).execute(&mut *tx).await?;
    sqlx::query("UPDATE studio_digital_policies SET artifact_id=$2 WHERE version_id=$1")
        .bind(design.version)
        .bind(artifact)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx,actor,"studio.design.digital_approve",json!({"request":request,"version":design.version,"artifact":artifact,"rights_confirmed":true})).await?;
    notify(
        &mut tx,
        design.customer,
        design.project,
        "digital_license",
        &format!("design-digital:{request}"),
        "Your approved design is available for private digital licensing.",
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/studio/services/{id}/design-digital",
            post(request_conversion),
        )
        .route(
            "/api/admin/studio/services/{id}/design-digital",
            post(approve),
        )
}

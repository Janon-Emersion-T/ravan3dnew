use super::*;
use axum::{extract::Path, routing::patch};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: i64,
    name: String,
    description: String,
}

async fn update(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
    Json(input): Json<Edit>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let name = addresses::clean(&input.name, 120, true)?;
    let description = clean(&input.description, 1200, true)?;
    if input.revision < 0
        || description
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    projects::lock(&mut tx, project, user).await?;
    let current:i64=sqlx::query_scalar(
        "SELECT v.metadata_revision FROM studio_versions v
         JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
         WHERE v.project_id=$1 AND v.id=$2
           AND (f.kind='uploaded' OR EXISTS (
                SELECT 1 FROM studio_versions shared
                JOIN studio_reviews r ON r.id=(SELECT max(id) FROM studio_reviews WHERE version_id=shared.id)
                WHERE shared.project_id=v.project_id AND shared.file_id=f.id AND r.decision='approved'))
         FOR UPDATE OF v",
    ).bind(project).bind(version).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if input.revision != current {
        return Err(CHANGED);
    }
    let revision:i64=sqlx::query_scalar(
        "UPDATE studio_versions SET display_name=$3,description=$4,metadata_revision=metadata_revision+1
         WHERE project_id=$1 AND id=$2 RETURNING metadata_revision",
    ).bind(project).bind(version).bind(name).bind(description).fetch_one(&mut *tx).await?;
    audit(
        &mut tx,
        user,
        "studio.version.metadata",
        json!({"project":project,"version":version,"metadata_revision":revision}),
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"metadata_revision":revision})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/studio/projects/{project}/versions/{version}/metadata",
        patch(update),
    )
}

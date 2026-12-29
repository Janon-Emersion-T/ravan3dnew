use super::*;
use axum::extract::Path;

static EXPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn export(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version, format)): Path<(Uuid, Uuid, geometry::export::Format)>,
) -> Result<Response> {
    let customer = owner(&db, &h).await?;
    let permit = EXPORTS.try_acquire().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Model exports are busy. Try again shortly.",
        )
    })?;
    let (source,units):(Vec<u8>,String)=sqlx::query_as(
        "SELECT f.contents,coalesce(v.geometry->>'coordinate_units','') FROM studio_versions v
         JOIN studio_projects p ON p.id=v.project_id JOIN studio_files f ON f.id=v.file_id AND f.project_id=p.id
         WHERE v.project_id=$1 AND v.id=$2 AND p.user_id=$3 AND p.state<>'deleted' AND f.mime='model/gltf-binary'
           AND EXISTS(SELECT 1 FROM studio_local_export_versions e WHERE e.id=v.id)",
    ).bind(project).bind(version).bind(customer).fetch_optional(&db).await?.ok_or(MISSING)?;
    if format.requires_mm() && units != "mm" {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Normalize this approved model to millimetres before manufacturing export.",
        ));
    }
    let contents = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        format.encode(source)
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    Ok((
        [
            ("content-type", format.mime().to_owned()),
            ("cache-control", "private, no-store".into()),
            ("x-content-type-options", "nosniff".into()),
            (
                "content-disposition",
                format!("attachment; filename=approved-model.{}", format.suffix()),
            ),
        ],
        contents,
    )
        .into_response())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/studio/projects/{id}/versions/{version}/export/{format}",
        get(export),
    )
}

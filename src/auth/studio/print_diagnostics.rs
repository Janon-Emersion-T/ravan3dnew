use super::*;
use axum::extract::{Path, Query};

static DIAGNOSTICS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize)]
struct Threshold {
    threshold_mm: Option<f64>,
}

async fn measure(
    db: &PgPool,
    project: Uuid,
    version: Uuid,
    customer: Option<Uuid>,
    input: Threshold,
) -> Result<Response> {
    let threshold = input.threshold_mm.unwrap_or(1.2);
    if !(0.05..=100.).contains(&threshold) {
        return Err(bad());
    }
    let permit = DIAGNOSTICS.try_acquire().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Geometry diagnostics are busy. Try again shortly.",
        )
    })?;
    let bytes:Vec<u8>=sqlx::query_scalar(
        "SELECT f.contents FROM studio_versions v
         JOIN studio_projects p ON p.id=v.project_id JOIN studio_files f ON f.id=v.file_id AND f.project_id=p.id
         WHERE v.id=$1 AND p.id=$2 AND p.state<>'deleted' AND ($3::uuid IS NULL OR p.user_id=$3)
           AND ($3 IS NULL OR f.kind='uploaded' OR (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved')
           AND f.mime='model/gltf-binary' AND v.geometry->>'coordinate_units'='mm'",
    ).bind(version).bind(project).bind(customer).fetch_optional(db).await?.ok_or(MISSING)?;
    let report = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        geometry::solid::wall_report(&bytes, threshold)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
    .map_err(|error| {
        if error.0 == StatusCode::UNPROCESSABLE_ENTITY {
            Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Wall thickness could not be sampled on this model. Request professional review.",
            )
        } else {
            error
        }
    })?;
    Ok(private(
        json!({"method":"sampled_inward_rays","report":report}),
    ))
}

async fn customer(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
    Query(input): Query<Threshold>,
) -> Result<Response> {
    measure(&db, project, version, Some(owner(&db, &h).await?), input).await
}

async fn staff_report(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
    Query(input): Query<Threshold>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    measure(&db, project, version, None, input).await
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/studio/projects/{id}/versions/{version}/wall-thickness",
            get(customer),
        )
        .route(
            "/api/admin/studio/projects/{id}/versions/{version}/wall-thickness",
            get(staff_report),
        )
}

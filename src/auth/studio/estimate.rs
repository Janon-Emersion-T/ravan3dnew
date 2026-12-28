use super::*;
use crate::auth::manufacturing_estimate::{
    self as estimation, Evidence, Material, MeshMeasurements,
};

pub(super) async fn calculate(
    db: &PgPool,
    p: &projects::Project,
    version: Uuid,
) -> Result<estimation::Estimate> {
    let mut tx = db.begin().await?;
    let raw:Option<String>=sqlx::query_scalar(
        "SELECT v.geometry::text FROM studio_versions v JOIN studio_files f ON f.id=v.file_id
         WHERE v.id=$1 AND v.project_id=$2 AND (f.kind='uploaded' OR
          (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved')",
    ).bind(version).bind(p.id).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let shape: geometry::Geometry =
        serde_json::from_str(raw.as_deref().ok_or(MISSING)?).map_err(|_| UNAVAILABLE)?;
    let s = parse(&p.specification)?;
    let options = materials::selection(&mut tx, p.id, version).await?;
    let estimate = from_geometry(&mut tx, p.id, version, shape, &s, options.as_ref()).await?;
    tx.commit().await?;
    Ok(estimate)
}

pub(super) async fn from_geometry(
    tx: &mut Tx<'_>,
    project: Uuid,
    version: Uuid,
    shape: geometry::Geometry,
    specification: &Value,
    options: Option<&Value>,
) -> Result<estimation::Estimate> {
    let name = options
        .map_or_else(
            || specification["material"].as_str(),
            |value| value["material"].as_str(),
        )
        .ok_or_else(bad)?;
    let material: Material =
        sqlx::query_as("SELECT * FROM studio_materials WHERE name=$1 AND enabled")
            .bind(name)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "The selected material has no configured estimate",
            ))?;
    let millimetres = shape.coordinate_units == "mm";
    let evidence = if millimetres {
        evidence(tx, project, version, &material, options).await?
    } else {
        Evidence::default()
    };
    estimation::mesh(
        MeshMeasurements {
            dimensions: shape.dimensions,
            solid_volume: shape.solid_volume,
            surface_area: shape.surface_area,
            millimetres,
        },
        specification,
        &material,
        options,
        evidence,
    )
}

async fn evidence(
    tx: &mut Tx<'_>,
    project: Uuid,
    version: Uuid,
    material: &Material,
    options: Option<&Value>,
) -> Result<Evidence> {
    let approved_weight_g: Option<i32> = sqlx::query_scalar(
        "SELECT CASE WHEN decision='approved' THEN approved_weight_g END FROM studio_reviews
         WHERE version_id=$1 ORDER BY id DESC LIMIT 1",
    )
    .bind(version)
    .fetch_optional(&mut **tx)
    .await?
    .flatten();
    // The bundled slicer profile uses FFF with no supports. Its result cannot
    // substitute for a resin, multicolor or support-inclusive profile.
    let compatible = material.support_percent == 0
        && options.is_some_and(|option| {
            option["technology"].as_str().is_some_and(|value| {
                value.eq_ignore_ascii_case("fff") || value.eq_ignore_ascii_case("fdm")
            }) && option["colors"]
                .as_array()
                .is_some_and(|colors| colors.len() == 1)
        });
    let slice = if compatible {
        sqlx::query_as(
            "SELECT id,seconds,material_mg,profile_name,profile_revision,profile_parameters FROM studio_slice_jobs
             WHERE project_id=$1 AND version_id=$2 AND status='complete'
               AND (profile_parameters->>'density_mg_per_cm3')::int=$3
               AND (profile_parameters->>'infill_percent')::int=$4
               AND (profile_parameters->>'perimeters')::int*(profile_parameters->>'nozzle_microns')::int=$5
             ORDER BY finished_at DESC,id LIMIT 1",
        ).bind(project).bind(version).bind(material.density_mg_per_cm3).bind(material.infill_percent)
         .bind(material.shell_microns).fetch_optional(&mut **tx).await?
    } else {
        None
    };
    Ok(Evidence {
        approved_weight_g,
        slice,
    })
}

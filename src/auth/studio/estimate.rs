use super::*;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(FromRow, Deserialize, Serialize)]
pub(super) struct Material {
    pub name: String,
    pub enabled: bool,
    pub density_mg_per_cm3: i32,
    pub cents_per_kg: i64,
    pub speed_mm3_per_minute: i32,
    pub printer_cents_hour: i64,
    pub labor_cents: i64,
    pub setup_cents: i64,
    pub shell_microns: i32,
    pub infill_percent: i32,
    pub support_percent: i32,
    pub waste_percent: i32,
    pub margin_basis_points: i32,
    pub minimum_cents: i64,
    pub printer_width_mm: i32,
    pub printer_height_mm: i32,
    pub printer_depth_mm: i32,
}

#[derive(Serialize)]
pub(super) struct Estimate {
    pub width_mm: i32,
    pub height_mm: i32,
    pub depth_mm: i32,
    pub model_volume_mm3: i64,
    pub estimated_weight_g: i64,
    pub material_consumption_g: i64,
    pub print_minutes: i64,
    pub quantity: i32,
    pub total_cents: i64,
    pub option_premium_cents: i64,
}

fn ceil(n: i128, d: i128) -> i128 {
    n.div_euclid(d) + i128::from(n.rem_euclid(d) > 0)
}

fn estimate(
    g: geometry::Geometry,
    spec: &Value,
    material: &Material,
    options: Option<&Value>,
) -> Result<Estimate> {
    const INVALID: Error = Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "A bounded closed mesh and physical dimensions are required for an estimate",
    );
    let physical = options.is_some() && g.coordinate_units == "mm";
    let dimension = |key: &str, axis: usize| {
        if physical {
            Some(g.dimensions[axis].ceil() as i64)
        } else {
            spec[key].as_i64()
        }
    };
    let w = dimension("width_mm", 0).ok_or({
        Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Supply width, height and depth in the project specification",
        )
    })?;
    let h = dimension("height_mm", 1).ok_or(Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Supply height in the project specification",
    ))?;
    let d = dimension("depth_mm", 2).ok_or(Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Supply depth in the project specification",
    ))?;
    if w > i64::from(material.printer_width_mm)
        || h > i64::from(material.printer_height_mm)
        || d > i64::from(material.printer_depth_mm)
    {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Model dimensions exceed the configured printer build volume",
        ));
    }
    if g.dimensions.iter().any(|n| *n <= 0.) {
        return Err(INVALID);
    }
    let scale = [w, h, d]
        .map(|i| i as f64)
        .into_iter()
        .zip(g.dimensions)
        .map(|(x, y)| if physical { 1. } else { x / y })
        .collect::<Vec<_>>();
    let volume = g.solid_volume.ok_or(INVALID)? * scale.iter().product::<f64>();
    // An upper estimate for area under non-uniform scaling. Do not use bounding-box volume as solid volume.
    let area = g.surface_area
        * (scale[0] * scale[1])
            .max(scale[0] * scale[2])
            .max(scale[1] * scale[2]);
    if !volume.is_finite()
        || !(0.00001..=1e15).contains(&volume)
        || !area.is_finite()
        || area > 1e14
    {
        return Err(INVALID);
    }
    let volume = volume.ceil() as i128;
    let shell = ceil(
        area.ceil() as i128 * i128::from(material.shell_microns),
        1000,
    )
    .min(volume);
    let filled = shell + ceil((volume - shell) * i128::from(material.infill_percent), 100);
    let supports = ceil(filled * i128::from(material.support_percent), 100);
    let used = ceil(
        (filled + supports) * i128::from(100 + material.waste_percent),
        100,
    );
    let density = i128::from(material.density_mg_per_cm3);
    let minutes = ceil(filled + supports, i128::from(material.speed_mm3_per_minute));
    let material_cost = ceil(
        used * density * i128::from(material.cents_per_kg),
        1_000_000_000,
    );
    let printer_cost = ceil(minutes * i128::from(material.printer_cents_hour), 60);
    let quantity = spec["quantity"].as_i64().unwrap_or(1);
    let cost = (material_cost + printer_cost + i128::from(material.labor_cents))
        * i128::from(quantity)
        + i128::from(material.setup_cents);
    let option_premium = i128::from(
        options
            .and_then(|o| o["unit_premium_cents"].as_i64())
            .unwrap_or(0),
    ) * i128::from(quantity);
    let total = ceil(
        cost * 10000,
        i128::from(10000 - material.margin_basis_points),
    )
    .max(i128::from(material.minimum_cents))
        + option_premium;
    if total > 100_000_000 {
        return Err(INVALID);
    }
    let to_i64 = |x| i64::try_from(x).map_err(|_| INVALID);
    Ok(Estimate {
        width_mm: w as i32,
        height_mm: h as i32,
        depth_mm: d as i32,
        model_volume_mm3: to_i64(volume)?,
        estimated_weight_g: to_i64(ceil(filled * density, 1_000_000))?,
        material_consumption_g: to_i64(ceil(used * density, 1_000_000))?,
        print_minutes: to_i64(minutes)?,
        quantity: quantity as i32,
        total_cents: to_i64(total)?,
        option_premium_cents: to_i64(option_premium)?,
    })
}

pub(super) async fn calculate(
    db: &PgPool,
    p: &projects::Project,
    version: Uuid,
) -> Result<Estimate> {
    let raw:String=sqlx::query_scalar(
        "SELECT v.geometry::text FROM studio_versions v JOIN studio_files f ON f.id=v.file_id
         WHERE v.id=$1 AND v.project_id=$2 AND (f.kind='uploaded' OR
          (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved')",
    ).bind(version).bind(p.id).fetch_optional(db).await?.ok_or(MISSING)?;
    let shape = serde_json::from_str(&raw).map_err(|_| UNAVAILABLE)?;
    let s = parse(&p.specification)?;
    let mut tx = db.begin().await?;
    let options = materials::selection(&mut tx, p.id, version).await?;
    let name = options
        .as_ref()
        .map_or_else(
            || s["material"].as_str(),
            |value| value["material"].as_str(),
        )
        .ok_or_else(bad)?;
    let material = sqlx::query_as("SELECT * FROM studio_materials WHERE name=$1 AND enabled")
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The selected material has no configured estimate",
        ))?;
    tx.commit().await?;
    estimate(shape, &s, &material, options.as_ref())
}

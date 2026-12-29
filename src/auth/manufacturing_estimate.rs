use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::FromRow;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    CatalogReference,
    Formula,
    OperationalSlicer,
    StaffApproved,
}

pub(super) struct MeshMeasurements {
    pub dimensions: [f64; 3],
    pub solid_volume: Option<f64>,
    pub surface_area: f64,
    pub millimetres: bool,
}

#[derive(FromRow, Serialize)]
pub(super) struct Slice {
    pub id: uuid::Uuid,
    pub seconds: i32,
    pub material_mg: i32,
    pub profile_name: String,
    pub profile_revision: i32,
    pub profile_parameters: Value,
}

#[derive(Default)]
pub(super) struct Evidence {
    pub slice: Option<Slice>,
    pub approved_weight_g: Option<i32>,
}

pub(super) struct CatalogEstimate {
    pub weight_g: i64,
    pub print_minutes: i64,
    pub subtotal_cents: i64,
}

pub(super) fn catalog_reference(
    original: [i32; 3],
    dimensions: [i32; 3],
    weight_g: i32,
    print_minutes: i32,
    unit_cents: i64,
    surcharge_cents: i64,
    quantity: i32,
) -> Result<CatalogEstimate> {
    let volume = |size: [i32; 3]| size.into_iter().map(i128::from).product::<i128>();
    let reference = volume(original);
    let shape = volume(dimensions);
    if reference <= 0 || shape <= 0 {
        return Err(bad());
    }
    let scaled = |value: i64| ceil(i128::from(value) * shape, reference);
    let total = (scaled(unit_cents) + i128::from(surcharge_cents)) * i128::from(quantity);
    Ok(CatalogEstimate {
        weight_g: i64::try_from(scaled(i64::from(weight_g))).map_err(|_| bad())?,
        print_minutes: i64::try_from(scaled(i64::from(print_minutes))).map_err(|_| bad())?,
        subtotal_cents: i64::try_from(total).map_err(|_| bad())?,
    })
}

#[derive(Clone, FromRow, Deserialize, Serialize)]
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
    pub model_surface_mm2: i64,
    pub source: Source,
    pub weight_source: Source,
    pub print_seconds: i64,
    pub slice: Option<Slice>,
    pub material: Material,
    pub estimated_weight_g: i64,
    pub material_consumption_g: i64,
    pub print_minutes: i64,
    pub quantity: i32,
    pub total_cents: i64,
    pub production_cost_cents: i64,
    pub option_premium_cents: i64,
}

fn ceil(n: i128, d: i128) -> i128 {
    n.div_euclid(d) + i128::from(n.rem_euclid(d) > 0)
}

pub(super) fn mesh(
    g: MeshMeasurements,
    spec: &Value,
    material: &Material,
    options: Option<&Value>,
    evidence: Evidence,
) -> Result<Estimate> {
    const INVALID: Error = Error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "A bounded closed mesh and physical dimensions are required for an estimate",
    );
    let physical = g.millimetres;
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
    if [w, h, d].iter().any(|size| *size <= 0)
        || w > i64::from(material.printer_width_mm)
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
    let formula_minutes = ceil(filled + supports, i128::from(material.speed_mm3_per_minute));
    let (source, consumption_mg, seconds, printer_cost) = if let Some(slice) = &evidence.slice {
        let seconds = i128::from(slice.seconds);
        let consumed = ceil(
            i128::from(slice.material_mg) * i128::from(100 + material.waste_percent),
            100,
        );
        (
            Source::OperationalSlicer,
            consumed,
            seconds,
            ceil(seconds * i128::from(material.printer_cents_hour), 3600),
        )
    } else {
        (
            Source::Formula,
            ceil(used * density, 1000),
            formula_minutes * 60,
            ceil(
                formula_minutes * i128::from(material.printer_cents_hour),
                60,
            ),
        )
    };
    let material_cost = if evidence.slice.is_some() {
        ceil(
            consumption_mg * i128::from(material.cents_per_kg),
            1_000_000,
        )
    } else {
        ceil(
            used * density * i128::from(material.cents_per_kg),
            1_000_000_000,
        )
    };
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
        model_surface_mm2: area.ceil() as i64,
        source,
        weight_source: if evidence.approved_weight_g.is_some() {
            Source::StaffApproved
        } else {
            Source::Formula
        },
        estimated_weight_g: evidence
            .approved_weight_g
            .map(i64::from)
            .unwrap_or(to_i64(ceil(filled * density, 1_000_000))?),
        material_consumption_g: to_i64(ceil(consumption_mg, 1000))?,
        print_minutes: to_i64(ceil(seconds, 60))?,
        print_seconds: to_i64(seconds)?,
        slice: evidence.slice,
        material: material.clone(),
        quantity: quantity as i32,
        total_cents: to_i64(total)?,
        production_cost_cents: to_i64(cost + option_premium)?,
        option_premium_cents: to_i64(option_premium)?,
    })
}

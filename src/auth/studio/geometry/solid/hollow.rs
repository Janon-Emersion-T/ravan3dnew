use super::*;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Shell {
    pub thickness_mm: f64,
    pub opening_diameter_mm: f64,
}

pub(super) fn modify(
    source: &Manifold,
    triangles: &Triangles,
    input: Shell,
) -> Result<(Manifold, f64)> {
    let thickness = input.thickness_mm;
    let diameter = input.opening_diameter_mm;
    if !(1.2..=20.).contains(&thickness) || !(2. ..=40.).contains(&diameter) {
        return Err(REJECTED);
    }
    let (low, high, outer_volume) =
        super::super::personalization::rectangular_solid(triangles).map_err(|_| REJECTED)?;
    let size: [f64; 3] = std::array::from_fn(|axis| high[axis] - low[axis] - 2. * thickness);
    let [w, h, d] = size;
    if h < 3. || w < diameter + 3. || d < diameter + 3. {
        return Err(REJECTED);
    }
    let [x, y, z] = std::array::from_fn(|axis| (low[axis] + high[axis]) / 2.);
    let cavity = Manifold::cube(Vec3::new(w, h, d), true).translate(Vec3::new(x, y, z));
    let opening =
        Manifold::cylinder_centered(thickness + 0.5, diameter / 2., diameter / 2., 64, true)
            .rotate(-90., 0., 0.)
            .translate(Vec3::new(x, low[1] + thickness / 2., z));
    let cutter = cavity.union(&opening);
    if !positive(&cutter) || cutter.decompose().len() != 1 {
        return Err(REJECTED);
    }
    let opening_area = 32. * (diameter / 2.).powi(2) * (std::f64::consts::TAU / 64.).sin();
    let expected = outer_volume - w * h * d - opening_area * thickness;
    if expected <= 0. {
        return Err(REJECTED);
    }
    Ok((source.difference(&cutter), expected))
}

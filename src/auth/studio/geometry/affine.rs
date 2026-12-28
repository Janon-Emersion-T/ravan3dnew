use super::*;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::auth::studio) enum Edit {
    Mirror { axis: Axis },
    ConvertUnits { from: Unit },
    Duplicate { axis: Axis, gap_mm: f64 },
    ExtractComponent { index: u8 },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::auth::studio) enum Unit {
    Millimetre,
    Centimetre,
    Metre,
    Inch,
    Foot,
}

impl Unit {
    fn mm_per_unit(self) -> f64 {
        match self {
            Self::Millimetre => 1.,
            Self::Centimetre => 10.,
            Self::Metre => 1000.,
            Self::Inch => 25.4,
            Self::Foot => 304.8,
        }
    }
}

pub(in crate::auth::studio) fn apply(
    bytes: &[u8],
    units: &str,
    edit: Edit,
) -> Result<(Vec<u8>, Geometry)> {
    if let Edit::ExtractComponent { index } = edit {
        return solid::extract_component(bytes, units, index);
    }
    let mesh = read("model/gltf-binary", bytes)?;
    let source = analyse(&mesh, units)?;
    let mut matrix = IDENTITY;
    let (units, scale) = match edit {
        Edit::Mirror { axis } => {
            let axis = match axis {
                Axis::X => 0,
                Axis::Y => 1,
                Axis::Z => 2,
            };
            matrix[axis][axis] = -1.;
            (units, 1.)
        }
        Edit::ConvertUnits { from } => {
            if units == "mm" {
                return Err(Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "This model already uses millimetres",
                ));
            }
            let scale = from.mm_per_unit();
            for (axis, column) in matrix[..3].iter_mut().enumerate() {
                column[axis] = scale;
            }
            ("mm", scale)
        }
        Edit::Duplicate { axis, gap_mm } => return duplicate(mesh, &source, axis, gap_mm),
        Edit::ExtractComponent { .. } => unreachable!(),
    };
    let output = transform_glb(bytes, matrix)?;
    let geometry = analyse(&read("model/gltf-binary", &output)?, units)?;
    let verified =
        |actual: f64, expected: f64| (actual - expected).abs() <= (expected.abs() * 1e-6).max(1e-8);
    if geometry.triangles != source.triangles
        || geometry.closed_edges != source.closed_edges
        || geometry
            .dimensions
            .into_iter()
            .zip(source.dimensions)
            .any(|(actual, before)| {
                !verified(actual, before * scale) || (units == "mm" && actual > 10_000.)
            })
        || source.solid_volume.is_some_and(|volume| {
            geometry
                .solid_volume
                .is_none_or(|actual| !verified(actual, volume * scale.powi(3)))
        })
    {
        return Err(INVALID);
    }
    Ok((output, geometry))
}

fn duplicate(
    mut mesh: Triangles,
    source: &Geometry,
    axis: Axis,
    gap_mm: f64,
) -> Result<(Vec<u8>, Geometry)> {
    let volume = source.solid_volume.ok_or(INVALID)?;
    if source.coordinate_units != "mm"
        || !(1. ..=1000.).contains(&gap_mm)
        || mesh.len() > 4000
        || source.integrity.as_ref().and_then(|i| i.face_crossing) != Some(false)
    {
        return Err(INVALID);
    }
    let axis = match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let width = source.dimensions[axis];
    if width * 2. + gap_mm > 10_000. {
        return Err(INVALID);
    }
    let count = mesh.len();
    let offset = width + gap_mm;
    mesh.reserve(count);
    for index in 0..count {
        mesh.push(mesh[index].map(|mut vertex| {
            vertex[axis] += offset;
            vertex
        }));
    }
    let output = encode_glb(&mesh)?;
    let geometry = analyse(&read("model/gltf-binary", &output)?, "mm")?;
    if geometry
        .solid_volume
        .is_none_or(|actual| (actual - 2. * volume).abs() > volume * 1e-5)
        || (geometry.dimensions[axis] - (2. * width + gap_mm)).abs() > (width * 1e-5).max(1e-5)
        || geometry.integrity.as_ref().and_then(|i| i.face_crossing) != Some(false)
    {
        return Err(INVALID);
    }
    Ok((output, geometry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_preserves_binary_mesh_and_positive_winding_and_units_scale_volume() {
        let a = [0., 0., 0.];
        let b = [2., 0., 0.];
        let c = [0., 3., 0.];
        let d = [0., 0., 4.];
        let source = encode_glb(&vec![[a, c, b], [a, b, d], [a, d, c], [b, c, d]])
            .ok()
            .unwrap();
        let (mirrored, geometry) = apply(&source, "model units", Edit::Mirror { axis: Axis::X })
            .ok()
            .unwrap();
        let binary = |bytes: &[u8]| {
            gltf::Glb::from_slice(bytes)
                .unwrap()
                .bin
                .unwrap()
                .into_owned()
        };
        assert_eq!(binary(&source), binary(&mirrored));
        let triangles = read("model/gltf-binary", &mirrored).ok().unwrap();
        assert_eq!(bounds(&triangles), ([-2., 0., 0.], [0., 3., 4.]));
        assert_eq!(geometry.solid_volume, Some(4.));
        let signed = triangles
            .iter()
            .map(|&[a, b, c]| dot(a, cross(b, c)) / 6.)
            .sum::<f64>();
        assert_eq!(signed, 4.);
        let (converted, geometry) = apply(
            &source,
            "model units",
            Edit::ConvertUnits {
                from: Unit::Centimetre,
            },
        )
        .ok()
        .unwrap();
        assert_eq!(binary(&source), binary(&converted));
        assert_eq!(geometry.dimensions, [20., 30., 40.]);
        assert_eq!(geometry.solid_volume, Some(4000.));
        assert!(apply(&converted, "mm", Edit::ConvertUnits { from: Unit::Inch }).is_err());
        let (_, copied) = apply(
            &converted,
            "mm",
            Edit::Duplicate {
                axis: Axis::X,
                gap_mm: 5.,
            },
        )
        .ok()
        .unwrap();
        assert_eq!(copied.dimensions, [45., 30., 40.]);
        assert_eq!(copied.solid_volume, Some(8000.));
    }
}

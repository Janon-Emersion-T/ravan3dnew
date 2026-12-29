use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    fmt::Write as _,
    io::{Cursor, Write as _},
};
use zip::{ZipWriter, write::SimpleFileOptions};

const EXPORT_LIMIT: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "This version needs a bounded, closed millimetre mesh for local manufacturing export",
);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::auth::studio) enum Format {
    Glb,
    Gltf,
    Stl,
    Obj,
    #[serde(rename = "3mf")]
    ThreeMf,
}

impl Format {
    pub(in crate::auth::studio) fn requires_mm(self) -> bool {
        matches!(self, Self::Stl | Self::Obj | Self::ThreeMf)
    }

    pub(in crate::auth::studio) fn mime(self) -> &'static str {
        match self {
            Self::Glb => "model/gltf-binary",
            Self::Gltf => "model/gltf+json",
            Self::Stl => "model/stl",
            Self::Obj => "model/obj",
            Self::ThreeMf => "model/3mf",
        }
    }

    pub(in crate::auth::studio) fn suffix(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Gltf => "gltf",
            Self::Stl => "stl",
            Self::Obj => "obj",
            Self::ThreeMf => "3mf",
        }
    }

    pub(in crate::auth::studio) fn encode(self, source: Vec<u8>) -> Result<Vec<u8>> {
        if !self.requires_mm() {
            crate::auth::previews::validate_glb(&source)?;
            return match self {
                Self::Glb => Ok(source),
                Self::Gltf => embedded_gltf(&source),
                _ => unreachable!(),
            };
        }
        let triangles = read("model/gltf-binary", &source)?;
        if triangles.len() > 10_000 {
            return Err(EXPORT_LIMIT);
        }
        let geometry = analyse(&triangles, "mm")?;
        if geometry.solid_volume.is_none()
            || geometry
                .integrity
                .as_ref()
                .and_then(|report| report.face_crossing)
                != Some(false)
        {
            return Err(EXPORT_LIMIT);
        }
        match self {
            Self::Stl => Ok(encode_stl(&triangles)),
            Self::Obj => obj(&triangles),
            Self::ThreeMf => three_mf(&triangles),
            _ => unreachable!(),
        }
    }
}

fn embedded_gltf(source: &[u8]) -> Result<Vec<u8>> {
    let glb = gltf::Glb::from_slice(source).map_err(|_| INVALID)?;
    let binary = glb.bin.ok_or(INVALID)?;
    let mut json: Value = serde_json::from_slice(&glb.json).map_err(|_| INVALID)?;
    let buffers = json["buffers"]
        .as_array_mut()
        .filter(|items| items.len() == 1)
        .ok_or(INVALID)?;
    let length = buffers[0]["byteLength"].as_u64().ok_or(INVALID)? as usize;
    let contents = binary.get(..length).ok_or(INVALID)?;
    buffers[0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(contents)
    ));
    let output = serde_json::to_vec(&json).map_err(|_| INVALID)?;
    if output.len() > super::super::files::MAX_MODEL {
        return Err(INVALID);
    }
    Ok(output)
}

fn indexed(triangles: &Triangles) -> (Vec<Point>, Vec<[usize; 3]>) {
    let mut vertices = Vec::new();
    let mut ids = HashMap::new();
    let faces = triangles
        .iter()
        .map(|face| {
            face.map(|point| {
                let key = point.map(|value| if value == 0. { 0 } else { value.to_bits() });
                *ids.entry(key).or_insert_with(|| {
                    let index = vertices.len();
                    vertices.push(point);
                    index
                })
            })
        })
        .collect();
    (vertices, faces)
}

fn obj(triangles: &Triangles) -> Result<Vec<u8>> {
    let (vertices, faces) = indexed(triangles);
    let mut output = String::from("# Ravan3D mesh. Coordinates in millimetres.\n");
    for [x, y, z] in vertices {
        writeln!(output, "v {x} {y} {z}").map_err(|_| INVALID)?;
    }
    for [a, b, c] in faces {
        writeln!(output, "f {} {} {}", a + 1, b + 1, c + 1).map_err(|_| INVALID)?;
    }
    Ok(output.into_bytes())
}

fn three_mf(triangles: &Triangles) -> Result<Vec<u8>> {
    let (vertices, faces) = indexed(triangles);
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" unit="millimeter">
<resources><object id="1" type="model"><mesh><vertices>"#,
    );
    for [x, y, z] in vertices {
        write!(xml, r#"<vertex x="{x}" y="{y}" z="{z}"/>"#).map_err(|_| INVALID)?;
    }
    xml.push_str("</vertices><triangles>");
    for [a, b, c] in faces {
        write!(xml, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#).map_err(|_| INVALID)?;
    }
    xml.push_str(
        r#"</triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#,
    );
    let types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#;
    let relations = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="r0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel" Target="/3D/model.model"/></Relationships>"#;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (path, contents) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", relations),
        ("3D/model.model", xml.as_str()),
    ] {
        zip.start_file(path, options).map_err(|_| INVALID)?;
        zip.write_all(contents.as_bytes()).map_err(|_| INVALID)?;
    }
    Ok(zip.finish().map_err(|_| INVALID)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_exports_keep_physical_bounds_and_closed_geometry() {
        let base = [[0., 0., 0.], [13., 0., 0.], [0., 7., 0.], [0., 0., 29.]];
        let [a, b, c, d] = base;
        let mut triangles = vec![[a, c, b], [a, b, d], [b, c, d], [a, d, c]];
        let extra = triangles
            .iter()
            .map(|tri| tri.map(|[x, y, z]| [x + 25., y, z]))
            .collect::<Vec<_>>();
        triangles.extend(extra);
        let bytes = encode_glb(&triangles).unwrap();
        for format in [
            Format::Glb,
            Format::Gltf,
            Format::Stl,
            Format::Obj,
            Format::ThreeMf,
        ] {
            let asset = format.encode(bytes.clone()).unwrap();
            let mesh = if matches!(format, Format::Gltf) {
                read("model/gltf-binary", &gltf_import::pack(&asset).unwrap()).unwrap()
            } else {
                read(format.mime(), &asset).unwrap()
            };
            let verified = analyse(&mesh, "mm").unwrap();
            assert_eq!(verified.dimensions, [38., 7., 29.]);
            assert!(verified.closed_edges);
            assert!((verified.solid_volume.unwrap() - 2. * 13. * 7. * 29. / 6.).abs() < 1e-6);
        }
    }
}

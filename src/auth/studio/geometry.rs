use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub(super) mod affine;
pub(super) mod artwork;
mod crossings;
pub(super) mod export;
pub(super) mod font_outline;
pub(super) mod gltf_import;
pub(super) mod personalization;
pub(crate) mod solid;
mod three_mf;

type Point = [f64; 3];
type Matrix = [[f64; 4]; 4];
pub(super) type Triangles = Vec<[Point; 3]>;
const MAX_TRIANGLES: usize = 160_000;
const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "This model has unsupported or invalid geometry",
);
const IDENTITY: Matrix = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct MeshIntegrity {
    boundary_edges: usize,
    non_manifold_edges: usize,
    inconsistent_edges: usize,
    degenerate_triangles: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face_crossing: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Geometry {
    pub dimensions: Point,
    pub surface_area: f64,
    pub solid_volume: Option<f64>,
    pub triangles: usize,
    pub closed_edges: bool,
    pub coordinate_units: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integrity: Option<MeshIntegrity>,
}

fn multiply(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|col| {
        std::array::from_fn(|row| (0..4).map(|k| a[k][row] * b[col][k]).sum())
    })
}
fn point(matrix: Matrix, p: [f32; 3]) -> Point {
    std::array::from_fn(|r| {
        matrix[3][r] + (0..3).map(|c| matrix[c][r] * f64::from(p[c])).sum::<f64>()
    })
}

fn node_triangles(
    node: gltf::Node<'_>,
    blob: &[u8],
    parent: Matrix,
    depth: u32,
    budget: &mut usize,
    output: &mut Triangles,
    require_uv: bool,
) -> Result<()> {
    if depth > 48 || *budget == 0 {
        return Err(INVALID);
    }
    *budget -= 1;
    let matrix = multiply(
        parent,
        node.transform().matrix().map(|col| col.map(f64::from)),
    );
    if let Some(mesh) = node.mesh() {
        let linear = |axis: usize| [matrix[axis][0], matrix[axis][1], matrix[axis][2]];
        let reflected = dot(cross(linear(0), linear(1)), linear(2)) < 0.;
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                return Err(INVALID);
            }
            let accessor = primitive.get(&gltf::Semantic::Positions).ok_or(INVALID)?;
            if accessor.sparse().is_some() || accessor.count() > MAX_TRIANGLES * 3 {
                return Err(INVALID);
            }
            if primitive
                .indices()
                .is_some_and(|a| a.sparse().is_some() || a.count() > MAX_TRIANGLES * 3)
            {
                return Err(INVALID);
            }
            let reader = primitive.reader(|buffer| (buffer.index() == 0).then_some(blob));
            if require_uv {
                let uv = reader.read_tex_coords(0).ok_or(INVALID)?.into_f32();
                if uv.len() != accessor.count() || uv.flatten().any(|v| !v.is_finite()) {
                    return Err(INVALID);
                }
            }
            let positions = reader
                .read_positions()
                .ok_or(INVALID)?
                .map(|p| point(matrix, p))
                .collect::<Vec<_>>();
            let indices = reader
                .read_indices()
                .map(|indices| indices.into_u32().collect::<Vec<_>>())
                .unwrap_or_else(|| (0..positions.len() as u32).collect());
            if indices.len() % 3 != 0 || output.len() + indices.len() / 3 > MAX_TRIANGLES {
                return Err(INVALID);
            }
            for tri in indices.as_chunks::<3>().0 {
                let get = |i: usize| positions.get(tri[i] as usize).copied().ok_or(INVALID);
                let mut triangle = [get(0)?, get(1)?, get(2)?];
                if reflected {
                    triangle.swap(1, 2);
                }
                output.push(triangle);
            }
        }
    }
    for child in node.children() {
        node_triangles(child, blob, matrix, depth + 1, budget, output, require_uv)?;
    }
    Ok(())
}

fn glb(bytes: &[u8], require_uv: bool) -> Result<Triangles> {
    super::super::previews::validate_glb(bytes)?;
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|_| INVALID)?;
    let blob = gltf.blob.as_deref().ok_or(INVALID)?;
    if gltf.buffers().len() != 1 || gltf.buffers().any(|b| b.length() > blob.len()) {
        return Err(INVALID);
    }
    // Guard buffer offsets before any accessor reader touches untrusted bytes.
    for view in gltf.views() {
        if view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > blob.len())
        {
            return Err(INVALID);
        }
    }
    for accessor in gltf.accessors() {
        if accessor.sparse().is_some() {
            return Err(INVALID);
        }
        let Some(v) = accessor.view() else {
            return Err(INVALID);
        };
        let stride = v.stride().unwrap_or(accessor.size());
        let required = accessor
            .count()
            .checked_sub(1)
            .and_then(|n| n.checked_mul(stride))
            .and_then(|n| n.checked_add(accessor.size()))
            .and_then(|n| n.checked_add(accessor.offset()));
        if required.is_none_or(|n| n > v.length()) {
            return Err(INVALID);
        }
    }
    let root = gltf
        .default_scene()
        .or_else(|| gltf.scenes().next())
        .ok_or(INVALID)?;
    let mut result = vec![];
    let mut budget = 4096;
    for node in root.nodes() {
        node_triangles(
            node,
            blob,
            IDENTITY,
            0,
            &mut budget,
            &mut result,
            require_uv,
        )?;
    }
    Ok(result)
}

fn ascii_point(tokens: &mut std::str::SplitAsciiWhitespace<'_>) -> Result<Point> {
    let mut point = [0.; 3];
    for value in &mut point {
        *value = tokens
            .next()
            .and_then(|n| n.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .ok_or(INVALID)?;
    }
    if tokens.next().is_some() {
        return Err(INVALID);
    }
    Ok(point)
}

fn ascii_stl(bytes: &[u8]) -> Result<Triangles> {
    let document = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut lines = document
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let mut triangles = Vec::new();
    while let Some(header) = lines.next() {
        if header.len() > 2048 || header.split_ascii_whitespace().next() != Some("solid") {
            return Err(INVALID);
        }
        loop {
            let line = lines.next().ok_or(INVALID)?;
            if line.len() > 2048 {
                return Err(INVALID);
            }
            let mut parts = line.split_ascii_whitespace();
            match parts.next() {
                Some("endsolid") => break,
                Some("facet") if parts.next() == Some("normal") => {
                    ascii_point(&mut parts)?;
                }
                _ => return Err(INVALID),
            }
            let mut outer = lines.next().ok_or(INVALID)?.split_ascii_whitespace();
            if outer.next() != Some("outer")
                || outer.next() != Some("loop")
                || outer.next().is_some()
                || triangles.len() == MAX_TRIANGLES
            {
                return Err(INVALID);
            }
            let mut triangle = [[0.; 3]; 3];
            for point in &mut triangle {
                let line = lines
                    .next()
                    .filter(|line| line.len() <= 2048)
                    .ok_or(INVALID)?;
                let mut vertex = line.split_ascii_whitespace();
                if vertex.next() != Some("vertex") {
                    return Err(INVALID);
                }
                *point = ascii_point(&mut vertex)?;
            }
            if lines.next() != Some("endloop") || lines.next() != Some("endfacet") {
                return Err(INVALID);
            }
            triangles.push(triangle);
        }
    }
    Ok(triangles)
}

fn stl(bytes: &[u8]) -> Result<Triangles> {
    let binary_count = bytes
        .get(80..84)
        .map(|count| u32::from_le_bytes(count.try_into().unwrap()) as usize);
    if !binary_count
        .is_some_and(|count| (1..=MAX_TRIANGLES).contains(&count) && bytes.len() == 84 + 50 * count)
    {
        return ascii_stl(bytes);
    }
    Ok(bytes[84..]
        .as_chunks::<50>()
        .0
        .iter()
        .map(|row| {
            std::array::from_fn(|v| {
                std::array::from_fn(|n| {
                    let start = 12 + v * 12 + n * 4;
                    f64::from(f32::from_le_bytes(
                        row[start..start + 4].try_into().unwrap(),
                    ))
                })
            })
        })
        .collect())
}

fn obj(bytes: &[u8]) -> Result<Triangles> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut vertices = Vec::new();
    let mut result = Vec::new();
    for line in text.lines() {
        if line.len() > 2048 {
            return Err(INVALID);
        }
        let mut tokens = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        match tokens.next() {
            Some("v") => {
                let mut coord = || {
                    tokens
                        .next()
                        .and_then(|n| n.parse::<f64>().ok())
                        .ok_or(INVALID)
                };
                if vertices.len() >= MAX_TRIANGLES * 3 {
                    return Err(INVALID);
                }
                vertices.push([coord()?, coord()?, coord()?]);
            }
            Some("f") => {
                let points = tokens
                    .map(|s| {
                        let i = s.split('/').next()?.parse::<i64>().ok()?;
                        let i = if i < 0 {
                            vertices.len() as i64 + i
                        } else {
                            i - 1
                        };
                        vertices.get(usize::try_from(i).ok()?).copied()
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or(INVALID)?;
                if points.len() != 3 || result.len() >= MAX_TRIANGLES {
                    return Err(INVALID);
                }
                result.push([points[0], points[1], points[2]]);
            }
            Some("mtllib" | "call") => return Err(INVALID),
            _ => {}
        }
    }
    Ok(result)
}

pub(super) fn read(mime: &str, bytes: &[u8]) -> Result<Triangles> {
    let triangles = match mime {
        "model/gltf-binary" => glb(bytes, false)?,
        "model/stl" => stl(bytes)?,
        "model/obj" => obj(bytes)?,
        "model/3mf" => three_mf::read(bytes)?,
        _ => return Err(INVALID),
    };
    checked_triangles(triangles)
}

pub(super) fn read_uv_glb(bytes: &[u8]) -> Result<Triangles> {
    checked_triangles(glb(bytes, true)?)
}

pub(super) fn read_3mf_export(bytes: &[u8]) -> Result<Triangles> {
    checked_triangles(three_mf::read_export(bytes)?)
}

fn checked_triangles(triangles: Triangles) -> Result<Triangles> {
    if triangles.is_empty()
        || triangles
            .iter()
            .flatten()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 1e8)
    {
        return Err(INVALID);
    }
    Ok(triangles)
}

fn delta(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn analyse(triangles: &Triangles, units: &str) -> Result<Geometry> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut area = 0.;
    let mut volume = 0.;
    let mut edges = HashMap::<([i64; 3], [i64; 3]), (u32, i32)>::new();
    let origin = triangles.first().ok_or(INVALID)?[0];
    let mut degenerate_triangles = 0;
    for [a, b, c] in triangles.iter().copied() {
        for p in [a, b, c] {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        let normal = cross(delta(b, a), delta(c, a));
        let surface = dot(normal, normal).sqrt() * 0.5;
        area += surface;
        degenerate_triangles += usize::from(surface <= 0.);
        volume += dot(delta(a, origin), cross(delta(b, origin), delta(c, origin))) / 6.;
        let [a, b, c] = [a, b, c].map(|p| p.map(|x| (x * 1_000_000.).round() as i64));
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let ((u, v), sign) = if u < v { ((u, v), 1) } else { ((v, u), -1) };
            let entry = edges.entry((u, v)).or_default();
            entry.0 += 1;
            entry.1 += sign;
        }
    }
    if !area.is_finite() || area <= 0. {
        return Err(INVALID);
    }
    let dimensions = delta(max, min);
    let face_crossing = crossings::crossing(triangles, origin, dimensions);
    let mut integrity = MeshIntegrity {
        boundary_edges: 0,
        non_manifold_edges: 0,
        inconsistent_edges: 0,
        degenerate_triangles,
        face_crossing,
    };
    for &(count, winding) in edges.values() {
        match count {
            1 => integrity.boundary_edges += 1,
            2 if winding != 0 => integrity.inconsistent_edges += 1,
            3.. => integrity.non_manifold_edges += 1,
            _ => {}
        }
    }
    let closed = integrity.boundary_edges == 0
        && integrity.non_manifold_edges == 0
        && integrity.inconsistent_edges == 0
        && integrity.degenerate_triangles == 0;
    Ok(Geometry {
        dimensions,
        surface_area: area,
        solid_volume: (closed
            && face_crossing != Some(true)
            && volume.is_finite()
            && volume.abs() > 0.)
            .then_some(volume.abs()),
        triangles: triangles.len(),
        closed_edges: closed,
        coordinate_units: units.into(),
        integrity: Some(integrity),
    })
}

pub(super) fn transform(triangles: &mut Triangles, axes: [f64; 3]) {
    for point in triangles.iter_mut().flatten() {
        for (value, factor) in point.iter_mut().zip(axes) {
            *value *= factor;
        }
    }
}

fn bounds(mesh: &Triangles) -> (Point, Point) {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for vertex in mesh.iter().flatten() {
        for axis in 0..3 {
            low[axis] = low[axis].min(vertex[axis]);
            high[axis] = high[axis].max(vertex[axis]);
        }
    }
    (low, high)
}

pub(in crate::auth) fn binary_stl_in_mm(glb: &[u8]) -> Result<Vec<u8>> {
    let triangles = read("model/gltf-binary", glb)?;
    let validated = analyse(&triangles, "mm")?;
    if validated.solid_volume.is_none() {
        return Err(INVALID);
    }
    Ok(encode_stl(&triangles))
}

fn encode_stl(triangles: &Triangles) -> Vec<u8> {
    let mut stl = vec![0; 80];
    let header = b"Ravan3D approved model - millimetres";
    stl[..header.len()].copy_from_slice(header);
    stl.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
    for &[a, b, c] in triangles {
        let normal = cross(delta(b, a), delta(c, a));
        let length = dot(normal, normal).sqrt();
        for value in normal
            .map(|value| value / length)
            .into_iter()
            .chain([a, b, c].into_iter().flatten())
        {
            stl.extend_from_slice(&(value as f32).to_le_bytes());
        }
        stl.extend([0, 0]);
    }
    stl
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Axis {
    X,
    Y,
    Z,
}

pub(super) fn rotate_glb(
    bytes: &[u8],
    axis: Axis,
    turns: u8,
    units: &str,
) -> Result<(Vec<u8>, Geometry)> {
    if !(1..=3).contains(&turns) {
        return Err(INVALID);
    }
    let axis = match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let next = (axis + 1) % 3;
    let last = (axis + 2) % 3;
    let mut quarter = IDENTITY;
    quarter[next][next] = 0.;
    quarter[last][last] = 0.;
    quarter[next][last] = 1.;
    quarter[last][next] = -1.;
    let matrix = (0..turns).fold(IDENTITY, |current, _| multiply(current, quarter));
    let transformed = transform_glb(bytes, matrix)?;
    let geometry = analyse(&read("model/gltf-binary", &transformed)?, units)?;
    Ok((transformed, geometry))
}

#[derive(Deserialize)]
#[serde(tag = "placement", rename_all = "snake_case")]
pub(super) enum Placement {
    Center,
    BuildPlate,
    Translate { x_mm: f64, y_mm: f64, z_mm: f64 },
}

pub(super) fn position_glb(
    bytes: &[u8],
    placement: Placement,
    units: &str,
) -> Result<(Vec<u8>, Geometry)> {
    if units != "mm" {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Set the model dimensions in millimetres before positioning it",
        ));
    }
    let (low, high) = bounds(&read("model/gltf-binary", bytes)?);
    let middle: Point = std::array::from_fn(|axis| -(high[axis] + low[axis]) * 0.5);
    let offset = match placement {
        Placement::Center => middle,
        Placement::BuildPlate => [middle[0], -low[1], middle[2]],
        Placement::Translate { x_mm, y_mm, z_mm } => [x_mm, y_mm, z_mm],
    };
    if offset.iter().any(|n| !(-10_000. ..=10_000.).contains(n)) {
        return Err(bad());
    }
    let mut matrix = IDENTITY;
    matrix[3][..3].copy_from_slice(&offset);
    let transformed = transform_glb(bytes, matrix)?;
    let mesh = read("model/gltf-binary", &transformed)?;
    let (actual_low, actual_high) = bounds(&mesh);
    if (0..3).any(|axis| {
        (actual_low[axis] - low[axis] - offset[axis]).abs() > 1e-6
            || (actual_high[axis] - high[axis] - offset[axis]).abs() > 1e-6
    }) {
        return Err(INVALID);
    }
    let geometry = analyse(&mesh, units)?;
    Ok((transformed, geometry))
}

fn transform_glb(bytes: &[u8], matrix: Matrix) -> Result<Vec<u8>> {
    super::super::previews::validate_glb(bytes)?;
    let source = gltf::Glb::from_slice(bytes).map_err(|_| INVALID)?;
    let mut document: Value = serde_json::from_slice(&source.json).map_err(|_| INVALID)?;
    let binary = source.bin.ok_or(INVALID)?.into_owned();
    let matrix: Vec<_> = matrix.into_iter().flatten().collect();

    let scenes = document
        .get_mut("scenes")
        .and_then(Value::as_array_mut)
        .ok_or(INVALID)?;
    if scenes.is_empty() || scenes.len() > 64 {
        return Err(INVALID);
    }
    let roots = scenes
        .iter_mut()
        .map(|scene| {
            let scene = scene.as_object_mut().ok_or(INVALID)?;
            let children = scene.remove("nodes").unwrap_or_else(|| json!([]));
            if !children.is_array() {
                return Err(INVALID);
            }
            Ok(children)
        })
        .collect::<Result<Vec<_>>>()?;
    let nodes = document
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .ok_or(INVALID)?;
    let first = nodes.len();
    for children in roots {
        nodes.push(json!({"children":children,"matrix":matrix}));
    }
    let scenes = document["scenes"].as_array_mut().ok_or(INVALID)?;
    for (index, scene) in scenes.iter_mut().enumerate() {
        scene["nodes"] = json!([first + index]);
    }
    pack_glb(&document, binary)
}

pub(super) fn encode_glb(triangles: &Triangles) -> Result<Vec<u8>> {
    let geometry = analyse(triangles, "model units")?;
    let mut binary = Vec::with_capacity(triangles.len() * 36);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in triangles.iter().flatten() {
        for i in 0..3 {
            let n = p[i] as f32;
            min[i] = min[i].min(n);
            max[i] = max[i].max(n);
            binary.extend_from_slice(&n.to_le_bytes());
        }
    }
    let document = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"buffers":[{"byteLength":binary.len()}],
        "bufferViews":[{"buffer":0,"byteLength":binary.len(),"target":34962}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":geometry.triangles*3,"min":min,"max":max}]
    });
    pack_glb(&document, binary)
}

fn pack_glb(document: &Value, mut binary: Vec<u8>) -> Result<Vec<u8>> {
    let mut body = serde_json::to_vec(document).map_err(|_| INVALID)?;
    while !binary.len().is_multiple_of(4) {
        binary.push(0);
    }
    while !body.len().is_multiple_of(4) {
        body.push(b' ');
    }
    let mut glb = b"glTF".to_vec();
    for word in [
        2,
        (28 + body.len() + binary.len()) as u32,
        body.len() as u32,
        0x4e4f534a,
    ] {
        glb.extend_from_slice(&word.to_le_bytes());
    }
    glb.extend(body);
    glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004e4942_u32.to_le_bytes());
    glb.extend(binary);
    Ok(glb)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_tetrahedron_volume_and_roundtrip() {
        let a = [0., 0., 0.];
        let b = [1., 0., 0.];
        let c = [0., 1., 0.];
        let d = [0., 0., 1.];
        let mesh = vec![[a, c, b], [a, b, d], [b, c, d], [c, a, d]];
        let g = analyse(&mesh, "mm").unwrap();
        assert!(g.closed_edges);
        assert!((g.solid_volume.unwrap() - 1. / 6.).abs() < 1e-9);
        let roundtrip = read("model/gltf-binary", &encode_glb(&mesh).unwrap()).unwrap();
        assert_eq!(roundtrip, mesh);
        let open = analyse(&vec![[a, b, c]], "mm").unwrap();
        assert!(!open.closed_edges);
        assert_eq!(open.integrity.unwrap().boundary_edges, 3);
    }

    #[test]
    fn intersecting_closed_shells_do_not_supply_an_estimated_volume() {
        let a = [0., 0., 0.];
        let b = [2., 0., 0.];
        let c = [0., 2., 0.];
        let d = [0., 0., 2.];
        let tetra = [[a, c, b], [a, b, d], [b, c, d], [c, a, d]];
        let clean = analyse(&tetra.to_vec(), "mm").unwrap();
        assert!(clean.solid_volume.is_some());
        let mut overlapping = tetra.to_vec();
        overlapping.extend(tetra.map(|triangle| {
            triangle.map(|point| [point[0] + 0.6, point[1] + 0.3, point[2] + 0.2])
        }));
        let result = analyse(&overlapping, "mm").unwrap();
        assert!(result.closed_edges);
        assert_eq!(result.integrity.unwrap().face_crossing, Some(true));
        assert!(result.solid_volume.is_none());
    }

    #[test]
    fn rotation_reorients_geometry_without_rewriting_mesh_buffers() {
        let mesh = vec![[[0., 0., 0.], [20., 0., 0.], [0., 30., 40.]]];
        let source = encode_glb(&mesh).unwrap();
        let (rotated, geometry) = rotate_glb(&source, Axis::X, 1, "mm").unwrap();
        assert_eq!(geometry.dimensions, [20., 40., 30.]);
        assert_eq!(geometry.coordinate_units, "mm");
        assert_eq!(
            read("model/gltf-binary", &rotated).unwrap(),
            vec![[[0., 0., 0.], [20., 0., 0.], [0., -40., 30.]]]
        );
        assert_eq!(
            gltf::Glb::from_slice(&source).unwrap().bin,
            gltf::Glb::from_slice(&rotated).unwrap().bin
        );
        assert!(rotate_glb(&source, Axis::X, 0, "mm").is_err());
    }

    #[test]
    fn position_preserves_mesh_buffers_and_sets_exact_bounds() {
        let mesh = vec![[[10., 3., 20.], [30., 3., 20.], [10., 33., 60.]]];
        let source = encode_glb(&mesh).unwrap();
        for (placement, low, high) in [
            (Placement::Center, [-10., -15., -20.], [10., 15., 20.]),
            (Placement::BuildPlate, [-10., 0., -20.], [10., 30., 20.]),
            (
                Placement::Translate {
                    x_mm: -3.,
                    y_mm: 12.,
                    z_mm: 0.5,
                },
                [7., 15., 20.5],
                [27., 45., 60.5],
            ),
        ] {
            let (positioned, geometry) = position_glb(&source, placement, "mm").unwrap();
            assert_eq!(
                bounds(&read("model/gltf-binary", &positioned).unwrap()),
                (low, high)
            );
            assert_eq!(geometry.dimensions, [20., 30., 40.]);
            assert_eq!(
                gltf::Glb::from_slice(&source).unwrap().bin,
                gltf::Glb::from_slice(&positioned).unwrap().bin
            );
        }
        assert!(position_glb(&source, Placement::Center, "model units").is_err());
    }

    #[test]
    fn smart_uv_requires_finite_texture_coordinates_for_each_vertex() {
        let mesh = vec![[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]];
        let plain = encode_glb(&mesh).unwrap();
        assert!(read_uv_glb(&plain).is_err());

        let source = gltf::Glb::from_slice(&plain).unwrap();
        let mut document: Value = serde_json::from_slice(&source.json).unwrap();
        let mut binary = source.bin.unwrap().into_owned();
        let offset = binary.len();
        for value in [0_f32, 0., 1., 0., 0., 1.] {
            binary.extend_from_slice(&value.to_le_bytes());
        }
        document["buffers"][0]["byteLength"] = json!(binary.len());
        document["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer":0,"byteOffset":offset,"byteLength":24,"target":34962
        }));
        document["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView":1,"componentType":5126,"type":"VEC2","count":3
        }));
        document["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"] = json!(1);
        let valid = pack_glb(&document, binary.clone()).unwrap();
        assert_eq!(read_uv_glb(&valid).unwrap(), mesh);
        binary[offset..offset + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(read_uv_glb(&pack_glb(&document, binary).unwrap()).is_err());
    }

    #[test]
    fn reads_ascii_stl_and_rejects_wrong_facet_shapes() {
        let mesh = "solid fixture\n facet normal 0 0 1\n outer loop\n vertex 0 0 0\n vertex 1 0 0\n vertex 0 1 0\n endloop\n endfacet\nendsolid fixture";
        let triangles = read("model/stl", mesh.as_bytes()).unwrap();
        assert_eq!(triangles, vec![[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]]);
        assert_eq!(analyse(&triangles, "mm").unwrap().surface_area, 0.5);
        assert!(
            read(
                "model/stl",
                mesh.replace("endloop", "vertex 0 0 1\n endloop").as_bytes()
            )
            .is_err()
        );
        assert!(
            read(
                "model/stl",
                mesh.replace("vertex 1 0 0", "vertex NaN 0 0").as_bytes()
            )
            .is_err()
        );
        assert!(read("model/stl", mesh.replace("endsolid fixture", "").as_bytes()).is_err());
    }
}

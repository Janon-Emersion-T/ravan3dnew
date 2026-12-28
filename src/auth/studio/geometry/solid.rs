use super::*;
use manifold_rust::{
    linalg::Vec3,
    manifold::Manifold,
    types::{Error as KernelError, MeshGL64},
};
use std::{
    io::{self, Read, Write},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod hollow;
pub(in crate::auth::studio) use hollow::Shell;
mod limits;
mod surface;
mod wall;
pub(in crate::auth::studio) use surface::Placement as SurfacePlacement;
pub(in crate::auth::studio) use wall::Report as WallReport;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Work {
    Primitive(Edit),
    Combine { edit: Edit, primary_bytes: usize },
    Surface(surface::SurfaceEdit),
    Contours(surface::ContourEdit),
    ExtractComponent(u8),
    WallThickness(f64),
    Hollow(Shell),
}

pub(crate) const WORKER_ARG: &str = "studio-solid-worker";
const MAX_INPUT: usize = 8 * 1024 * 1024;
const MAX_OUTPUT: usize = 512 * 1024;
const MAX_SOURCE_FACES: usize = 4_000;
const MAX_RESULT_FACES: usize = 8_000;
const DEADLINE: Duration = Duration::from_secs(12);
const REJECTED: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "The solid edit could not be verified. Adjust the tool or request professional design.",
);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Union,
    Subtract,
    Intersect,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "shape", rename_all = "snake_case", deny_unknown_fields)]
enum Tool {
    Box { size_mm: Point },
    Cylinder { diameter_mm: f64, height_mm: f64 },
    Version { version: Uuid },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Edit {
    operation: Operation,
    tool: Tool,
    center_mm: Point,
    rotation_deg: Point,
}

impl Edit {
    pub(in crate::auth::studio) fn operand(self) -> Option<Uuid> {
        match self.tool {
            Tool::Version { version } => Some(version),
            _ => None,
        }
    }

    fn tool(self, secondary: Option<&[u8]>) -> Result<Manifold> {
        if self
            .center_mm
            .iter()
            .any(|x| !(-10_000. ..=10_000.).contains(x))
            || self
                .rotation_deg
                .iter()
                .any(|x| !(-360. ..=360.).contains(x))
        {
            return Err(REJECTED);
        }
        let valid_size = |x: &f64| (1. ..=1_000.).contains(x);
        let shape = match self.tool {
            Tool::Box { size_mm: [x, y, z] } if [x, y, z].iter().all(valid_size) => {
                Manifold::cube(Vec3::new(x, y, z), true)
            }
            Tool::Cylinder {
                diameter_mm,
                height_mm,
            } if [diameter_mm, height_mm].iter().all(valid_size) => {
                Manifold::cylinder_centered(height_mm, diameter_mm / 2., diameter_mm / 2., 64, true)
            }
            Tool::Version { .. } => {
                let (triangles, _) = checked(secondary.ok_or(REJECTED)?, MAX_SOURCE_FACES)?;
                let operand = mesh(&triangles);
                if !positive(&operand) || operand.decompose().len() != 1 {
                    return Err(REJECTED);
                }
                operand
            }
            _ => return Err(REJECTED),
        };
        let [rx, ry, rz] = self.rotation_deg;
        let [x, y, z] = self.center_mm;
        Ok(shape.rotate(rx, ry, rz).translate(Vec3::new(x, y, z)))
    }
}

fn checked(bytes: &[u8], max_faces: usize) -> Result<(Triangles, Geometry)> {
    let triangles = read("model/gltf-binary", bytes)?;
    if triangles.len() > max_faces
        || triangles
            .iter()
            .flatten()
            .flatten()
            .any(|x| x.abs() > 20_000.)
    {
        return Err(REJECTED);
    }
    let geometry = analyse(&triangles, "mm")?;
    if geometry.solid_volume.is_none()
        || geometry.integrity.as_ref().and_then(|i| i.face_crossing) != Some(false)
    {
        return Err(REJECTED);
    }
    Ok((triangles, geometry))
}

fn mesh(triangles: &Triangles) -> Manifold {
    let mut mesh = MeshGL64 {
        num_prop: 3,
        ..Default::default()
    };
    let mut indices = HashMap::new();
    for position in triangles.iter().flatten().copied() {
        let key = position.map(|x| if x == 0. { 0 } else { x.to_bits() });
        let index = indices.entry(key).or_insert_with(|| {
            let index = mesh.vert_properties.len() as u64 / 3;
            mesh.vert_properties.extend(position);
            index
        });
        mesh.tri_verts.push(*index);
    }
    Manifold::from_mesh_gl64(&mesh)
}

fn positive(solid: &Manifold) -> bool {
    solid.status() == KernelError::NoError && solid.volume().is_finite() && solid.volume() > 0.
}

fn primitive(
    source: &Manifold,
    edit: Edit,
    tool: Manifold,
    tolerance: f64,
) -> Result<(Manifold, f64)> {
    let overlap = source.intersection(&tool);
    if !positive(&overlap) || overlap.volume() <= tolerance {
        return Err(REJECTED);
    }
    let overlap_volume = overlap.volume();
    let expected = match edit.operation {
        Operation::Union => source.volume() + tool.volume() - overlap_volume,
        Operation::Subtract => source.volume() - overlap_volume,
        Operation::Intersect => overlap_volume,
    };
    let result = match edit.operation {
        Operation::Union => source.union(&tool),
        Operation::Subtract => source.difference(&tool),
        Operation::Intersect => overlap,
    };
    Ok((result, expected))
}

fn calculate(bytes: &[u8], work: impl Into<Work>) -> Result<Vec<u8>> {
    let work = work.into();
    let (primary, secondary) = match work {
        Work::Combine { primary_bytes, .. } => {
            let (a, b) = bytes.split_at_checked(primary_bytes).ok_or(REJECTED)?;
            if a.len() > MAX_INPUT || b.len() > MAX_INPUT {
                return Err(REJECTED);
            }
            (a, Some(b))
        }
        _ if bytes.len() <= MAX_INPUT => (bytes, None),
        _ => return Err(REJECTED),
    };
    let (triangles, _) = checked(primary, MAX_SOURCE_FACES)?;
    let source = mesh(&triangles);
    if let Work::WallThickness(threshold) = work {
        if !positive(&source) {
            return Err(REJECTED);
        }
        let report = wall::sample(&triangles, threshold, source.decompose().len())?;
        return serde_json::to_vec(&report).map_err(|_| UNAVAILABLE);
    }
    if !positive(&source)
        || (!matches!(work, Work::ExtractComponent(_)) && source.decompose().len() != 1)
    {
        return Err(REJECTED);
    }
    let tolerance = (source.volume() * 1e-8).max(1e-6);
    let (result, expected) = match work {
        Work::Primitive(edit) | Work::Combine { edit, .. } => {
            primitive(&source, edit, edit.tool(secondary)?, tolerance)?
        }
        Work::Surface(edit) => edit.modify(&source, &triangles)?,
        Work::Contours(edit) => edit.modify(&source, &triangles)?,
        Work::WallThickness(_) => unreachable!(),
        Work::Hollow(input) => hollow::modify(&source, &triangles, input)?,
        Work::ExtractComponent(index) => {
            let mut components = source.decompose();
            if !(2..=16).contains(&components.len())
                || index == 0
                || components.iter().any(|part| !positive(part))
            {
                return Err(REJECTED);
            }
            let order = |solid: &Manifold| {
                let bounds = solid.bounding_box();
                [
                    bounds.min.x,
                    bounds.min.y,
                    bounds.min.z,
                    bounds.max.x,
                    bounds.max.y,
                    bounds.max.z,
                ]
            };
            components.sort_by(|a, b| {
                order(a)
                    .into_iter()
                    .zip(order(b))
                    .map(|(a, b)| a.total_cmp(&b))
                    .find(|order| order.is_ne())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let part = components
                .into_iter()
                .nth(usize::from(index - 1))
                .ok_or(REJECTED)?;
            let volume = part.volume();
            (part, volume)
        }
    };
    if !positive(&result)
        || (result.volume() - expected).abs() > tolerance
        || result.num_tri() > MAX_RESULT_FACES
        || result.decompose().len() != 1
        || (result.volume() - source.volume()).abs() <= tolerance
    {
        return Err(REJECTED);
    }
    let bytes = encode_solid(&result)?;
    let (_, geometry) = checked(&bytes, MAX_RESULT_FACES)?;
    if (geometry.solid_volume.ok_or(REJECTED)? - result.volume()).abs()
        > (result.volume() * 1e-5).max(1e-5)
    {
        return Err(REJECTED);
    }
    Ok(bytes)
}

fn encode_solid(result: &Manifold) -> Result<Vec<u8>> {
    let output = result.get_mesh_gl64(-1);
    let positions = output
        .vert_properties
        .chunks_exact(output.num_prop as usize)
        .collect::<Vec<_>>();
    let triangles = output
        .tri_verts
        .as_chunks::<3>()
        .0
        .iter()
        .map(|triangle| {
            triangle.map(|i| {
                positions[i as usize][..3]
                    .try_into()
                    .expect("three coordinates")
            })
        })
        .collect();
    encode_glb(&triangles)
}

pub(crate) fn worker() -> io::Result<()> {
    limits::apply()?;
    let mut input = io::stdin().lock();
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > 96 * 1024 {
        return Err(io::Error::other("invalid solid edit header size"));
    }
    let mut header = vec![0; length];
    input.read_exact(&mut header)?;
    let edit: Work = serde_json::from_slice(&header)?;
    let mut source = Vec::new();
    input
        .take(2 * MAX_INPUT as u64 + 1)
        .read_to_end(&mut source)?;
    if source.len() > 2 * MAX_INPUT {
        return Err(io::Error::other("solid edit input exceeds byte limit"));
    }
    match calculate(&source, edit) {
        Ok(bytes) => io::stdout().lock().write_all(&bytes),
        Err(_) => std::process::exit(2),
    }
}

async fn run_child(
    mut command: tokio::process::Command,
    header: &[u8],
    meshes: [&[u8]; 2],
    deadline: Duration,
) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::warn!(%error, "Studio solid worker launch failed");
            UNAVAILABLE
        })?;
    let mut input = child.stdin.take().ok_or(UNAVAILABLE)?;
    let output = child.stdout.take().ok_or(UNAVAILABLE)?;
    let exchange = async {
        let send = async move {
            input
                .write_all(&(header.len() as u32).to_le_bytes())
                .await?;
            input.write_all(header).await?;
            for mesh in meshes {
                input.write_all(mesh).await?;
            }
            input.shutdown().await
        };
        let receive = async {
            let mut bytes = Vec::new();
            output
                .take(MAX_OUTPUT as u64 + 1)
                .read_to_end(&mut bytes)
                .await?;
            Ok::<_, io::Error>(bytes)
        };
        tokio::join!(send, receive)
    };
    let outcome = tokio::time::timeout(deadline, async {
        let (sent, received) = exchange.await;
        let bytes = received?;
        if bytes.len() > MAX_OUTPUT {
            return Err(io::Error::other("solid edit output exceeds byte limit"));
        }
        Ok::<_, io::Error>((child.wait().await?, sent, bytes))
    })
    .await;
    match outcome {
        Ok(Ok((status, Ok(()), bytes))) if status.success() => Ok(bytes),
        Ok(Ok((status, _, _))) if status.code() == Some(2) => Err(REJECTED),
        failure => {
            match failure {
                Ok(Ok((status, _, _))) => tracing::warn!(%status, "Studio solid worker failed"),
                Ok(Err(error)) => tracing::warn!(%error, "Studio solid worker I/O failed"),
                Err(_) => tracing::warn!("Studio solid worker exceeded its deadline"),
            }
            let _ = child.kill().await;
            Err(UNAVAILABLE)
        }
    }
}

pub(in crate::auth::studio) fn apply(
    source: &[u8],
    units: &str,
    edit: Edit,
    secondary: Option<&[u8]>,
) -> Result<(Vec<u8>, Geometry)> {
    let work = if secondary.is_some() {
        Work::Combine {
            edit,
            primary_bytes: source.len(),
        }
    } else {
        Work::Primitive(edit)
    };
    run_meshes(source, secondary.unwrap_or_default(), units, work)
}

pub(in crate::auth::studio) fn apply_surface(
    source: &[u8],
    units: &str,
    placement: SurfacePlacement,
    raised: bool,
    pitch: f64,
    depth: f64,
    mask: &[Vec<bool>],
) -> Result<(Vec<u8>, Geometry)> {
    run(
        source,
        units,
        Work::Surface(surface::SurfaceEdit {
            placement,
            raised,
            pitch,
            depth,
            mask: mask.to_vec(),
        }),
    )
}

pub(in crate::auth::studio) fn apply_contours(
    source: &[u8],
    units: &str,
    placement: SurfacePlacement,
    raised: bool,
    depth: f64,
    rings: super::font_outline::Rings,
) -> Result<(Vec<u8>, Geometry)> {
    run(
        source,
        units,
        Work::Contours(surface::ContourEdit {
            placement,
            raised,
            depth,
            rings,
        }),
    )
}

pub(in crate::auth::studio) fn extract_component(
    source: &[u8],
    units: &str,
    index: u8,
) -> Result<(Vec<u8>, Geometry)> {
    run(source, units, Work::ExtractComponent(index))
}

fn run(source: &[u8], units: &str, edit: Work) -> Result<(Vec<u8>, Geometry)> {
    run_meshes(source, &[], units, edit)
}

fn run_meshes(
    source: &[u8],
    secondary: &[u8],
    units: &str,
    edit: Work,
) -> Result<(Vec<u8>, Geometry)> {
    let bytes = run_work(source, secondary, units, edit)?;
    let (_, geometry) = checked(&bytes, MAX_RESULT_FACES)?;
    Ok((bytes, geometry))
}

pub(in crate::auth::studio) fn hollow_solid(
    source: &[u8],
    units: &str,
    input: Shell,
) -> Result<(Vec<u8>, Geometry)> {
    run(source, units, Work::Hollow(input))
}

pub(in crate::auth::studio) fn wall_report(source: &[u8], threshold: f64) -> Result<WallReport> {
    let bytes = run_work(source, &[], "mm", Work::WallThickness(threshold))?;
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

fn run_work(source: &[u8], secondary: &[u8], units: &str, edit: Work) -> Result<Vec<u8>> {
    if units != "mm" || source.len() > MAX_INPUT || secondary.len() > MAX_INPUT {
        return Err(REJECTED);
    }
    let executable = std::env::current_exe().map_err(|_| UNAVAILABLE)?;
    let header = serde_json::to_vec(&edit).map_err(|_| REJECTED)?;
    let mut command = tokio::process::Command::new(executable);
    command.arg(WORKER_ARG).env_clear();
    tokio::runtime::Handle::current().block_on(run_child(
        command,
        &header,
        [source, secondary],
        DEADLINE,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl From<Edit> for Work {
        fn from(edit: Edit) -> Self {
            Self::Primitive(edit)
        }
    }

    #[test]
    fn limit_probe() {
        match std::env::var("RAVAN_SOLID_LIMIT_PROBE").as_deref() {
            Ok("stall") => std::thread::sleep(Duration::from_secs(10)),
            Ok("memory") => {
                limits::apply().unwrap();
                assert!(
                    Vec::<u8>::new()
                        .try_reserve_exact(768 * 1024 * 1024)
                        .is_err()
                );
            }
            Ok("output") => print!("{}", "x".repeat(MAX_OUTPUT + 1)),
            _ => {}
        }
    }

    #[tokio::test]
    async fn child_deadline_output_and_os_memory_limits() {
        let executable = std::env::current_exe().unwrap();
        let probe = |mode| {
            let mut command = tokio::process::Command::new(&executable);
            command
                .args(["limit_probe", "--nocapture"])
                .env_clear()
                .env("RAVAN_SOLID_LIMIT_PROBE", mode);
            command
        };
        let start = std::time::Instant::now();
        assert!(
            run_child(
                probe("stall"),
                b"{}",
                [b"", b""],
                Duration::from_millis(500)
            )
            .await
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(
            run_child(probe("output"), b"{}", [b"", b""], DEADLINE)
                .await
                .is_err()
        );
        assert!(
            run_child(probe("memory"), b"{}", [b"", b""], DEADLINE)
                .await
                .is_ok()
        );
    }

    fn source() -> Vec<u8> {
        glb_fixture(&Manifold::cube(Vec3::new(10., 10., 10.), true))
    }

    fn glb_fixture(solid: &Manifold) -> Vec<u8> {
        let mesh = solid.get_mesh_gl64(-1);
        let triangles = mesh
            .tri_verts
            .as_chunks::<3>()
            .0
            .iter()
            .map(|face| {
                face.map(|index| {
                    let start = index as usize * mesh.num_prop as usize;
                    mesh.vert_properties[start..start + 3].try_into().unwrap()
                })
            })
            .collect();
        encode_glb(&triangles).ok().unwrap()
    }

    fn edit(operation: Operation) -> Edit {
        Edit {
            operation,
            tool: Tool::Box { size_mm: [10.; 3] },
            center_mm: [5., 0., 0.],
            rotation_deg: [0.; 3],
        }
    }

    #[test]
    fn booleans_measure_material_and_bounds() {
        let source = source();
        for (operation, volume, width) in [
            (Operation::Union, 1500., 15.),
            (Operation::Subtract, 500., 5.),
            (Operation::Intersect, 500., 5.),
        ] {
            let output = calculate(&source, edit(operation)).ok().unwrap();
            let (_, report) = checked(&output, MAX_RESULT_FACES).ok().unwrap();
            assert_eq!(report.dimensions, [width, 10., 10.]);
            assert!(report.closed_edges);
            assert!((report.solid_volume.unwrap() - volume).abs() < 1e-6);
            assert!(binary_stl_in_mm(&output).is_ok());
        }
    }

    #[test]
    fn verifies_raised_and_recessed_relief_on_angled_cylinder_caps() {
        let base = Manifold::cylinder_centered(8., 12., 12., 64, true);
        let angled = base.rotate(30., 0., 0.);
        let bytes = glb_fixture(&angled);
        let before = checked(&bytes, MAX_SOURCE_FACES)
            .ok()
            .unwrap()
            .1
            .solid_volume
            .unwrap();
        let normal = [0., -0.5, 3_f64.sqrt() / 2.];
        let surface = |point: Point, normal: Point, raised| {
            Work::Surface(surface::SurfaceEdit {
                placement: serde_json::from_value(json!({
                    "point_mm": point, "outward_normal": normal, "rotation_deg": 23.
                }))
                .unwrap(),
                raised,
                pitch: 2.,
                depth: 1.,
                mask: vec![vec![true, false], vec![true, true]],
            })
        };
        for (raised, change) in [(true, 6.75), (false, -6.75)] {
            let output = calculate(&bytes, surface(normal.map(|x| x * 4.), normal, raised))
                .ok()
                .unwrap();
            let (_, geometry) = checked(&output, MAX_RESULT_FACES).ok().unwrap();
            assert!((geometry.solid_volume.unwrap() - before - change).abs() < 1e-4);
        }
        assert!(calculate(&bytes, surface([0., 0., 0.], normal, true)).is_err());
        let thin = glb_fixture(&Manifold::cylinder_centered(2., 12., 12., 64, true));
        assert!(calculate(&thin, surface([0., 0., 1.], [0., 0., 1.], false)).is_err());
    }

    #[test]
    fn hollows_rectangular_solids_with_a_clear_opening() {
        let model = glb_fixture(&Manifold::cube(Vec3::new(40., 20., 30.), true));
        let work = |thickness_mm, opening_diameter_mm| {
            Work::Hollow(Shell {
                thickness_mm,
                opening_diameter_mm,
            })
        };
        let output = calculate(&model, work(2., 6.)).unwrap();
        let (_, geometry) = checked(&output, MAX_RESULT_FACES).unwrap();
        let opening_volume = 32. * 9. * (std::f64::consts::TAU / 64.).sin() * 2.;
        assert_eq!(geometry.dimensions, [40., 20., 30.]);
        assert!(geometry.closed_edges && binary_stl_in_mm(&output).is_ok());
        assert!(
            (geometry.solid_volume.unwrap() - (24_000. - 36. * 16. * 26. - opening_volume)).abs()
                < 0.001
        );
        let sampled = calculate(&output, Work::WallThickness(1.5)).unwrap();
        let sampled: WallReport = serde_json::from_slice(&sampled).unwrap();
        assert_eq!(sampled.boundary_shells, 1);
        assert!((sampled.sampled_min_mm.unwrap() - 2.).abs() < 0.001);
        for unsupported in [work(0.5, 6.), work(10., 6.), work(2., 35.)] {
            assert!(calculate(&model, unsupported).is_err());
        }
        let cylinder = glb_fixture(&Manifold::cylinder_centered(30., 16., 16., 64, true));
        assert!(calculate(&cylinder, work(2., 6.)).is_err());
    }

    #[test]
    fn samples_slab_thickness_and_marks_thin_regions() {
        let plate = glb_fixture(&Manifold::cube(Vec3::new(40., 30., 0.8), true));
        let bytes = calculate(&plate, Work::WallThickness(1.2)).unwrap();
        let report: WallReport = serde_json::from_slice(&bytes).unwrap();
        assert!((report.sampled_min_mm.unwrap() - 0.8).abs() < 1e-5);
        assert!(report.thinner_than_threshold > 0);
        assert!(report.review_required);
        assert_eq!(report.boundary_shells, 1);
        let thick = glb_fixture(&Manifold::cube(Vec3::new(40., 30., 3.), true));
        let bytes = calculate(&thick, Work::WallThickness(1.2)).unwrap();
        let report: WallReport = serde_json::from_slice(&bytes).unwrap();
        assert!((report.sampled_min_mm.unwrap() - 3.).abs() < 1e-5);
        assert_eq!(report.thinner_than_threshold, 0);
        assert!(!report.review_required);
    }

    #[test]
    fn wraps_closed_contours_on_regular_cylinder_sides() {
        let model = Manifold::cylinder_centered(30., 16., 16., 64, true);
        let bytes = glb_fixture(&model);
        let (_, before) = checked(&bytes, MAX_SOURCE_FACES).unwrap();
        let angle = std::f64::consts::PI / 64.;
        let normal = [angle.cos(), angle.sin(), 0.];
        let point = normal.map(|value| value * 16. * angle.cos());
        let rings = vec![
            vec![[-3., -2.], [3., -2.], [3., 2.], [-3., 2.]],
            vec![[-1., -1.], [-1., 1.], [1., 1.], [1., -1.]],
        ];
        let work = |center, raised| {
            Work::Contours(surface::ContourEdit {
                placement: serde_json::from_value(json!({
                    "point_mm": center, "outward_normal": normal, "rotation_deg": 17.
                }))
                .unwrap(),
                depth: 1.,
                raised,
                rings: rings.clone(),
            })
        };
        for raised in [true, false] {
            let output = calculate(&bytes, work(point, raised)).unwrap();
            let (_, after) = checked(&output, MAX_RESULT_FACES).unwrap();
            assert!(after.closed_edges);
            assert!(binary_stl_in_mm(&output).is_ok());
            let change = after.solid_volume.unwrap() - before.solid_volume.unwrap();
            assert!(if raised {
                (15. ..25.).contains(&change)
            } else {
                (-25. ..-15.).contains(&change)
            });
        }
        let mut near_edge = point;
        near_edge[2] = 14.5;
        assert!(calculate(&bytes, work(near_edge, false)).is_err());
        let model = Manifold::cylinder_centered(40., 20., 20., 64, true);
        let bytes = glb_fixture(&model);
        let mask = [31_u8, 4, 4, 4, 4, 4, 31]
            .map(|line| (0..5).map(|col| line & (1 << (4 - col)) != 0).collect())
            .to_vec();
        let dot = Work::Surface(surface::SurfaceEdit {
            placement: serde_json::from_value(json!({
                "point_mm":normal.map(|value|value*20.*angle.cos()),
                "outward_normal":normal,"rotation_deg":17.
            }))
            .unwrap(),
            raised: true,
            pitch: 2.,
            depth: 1.,
            mask,
        });
        let output = calculate(&bytes, dot).unwrap();
        assert!(binary_stl_in_mm(&output).is_ok());
    }

    #[test]
    fn extrudes_closed_contours_and_preserves_the_inner_void() {
        let rings = vec![
            vec![[-2., -2.], [2., -2.], [2., 2.], [-2., 2.]],
            vec![[-1., -1.], [-1., 1.], [1., 1.], [1., -1.]],
        ];
        for (raised, volume) in [(true, 1012.), (false, 988.)] {
            let work = Work::Contours(surface::ContourEdit {
                placement: serde_json::from_value(json!({
                    "point_mm": [0., 0., 5.], "outward_normal": [0., 0., 1.], "rotation_deg": 0.
                }))
                .unwrap(),
                depth: 1.,
                raised,
                rings: rings.clone(),
            });
            let output = calculate(&source(), work).ok().unwrap();
            let (_, report) = checked(&output, MAX_RESULT_FACES).ok().unwrap();
            assert!(report.closed_edges);
            assert!((report.solid_volume.unwrap() - volume).abs() < 1e-6);
        }
    }

    #[test]
    fn combines_a_second_closed_mesh_in_model_coordinates() {
        let primary = source();
        let secondary = glb_fixture(&Manifold::cube(Vec3::new(8., 8., 8.), true));
        let joined = [primary.as_slice(), secondary.as_slice()].concat();
        let union = calculate(
            &joined,
            Work::Combine {
                edit: Edit {
                    operation: Operation::Union,
                    tool: Tool::Version {
                        version: Uuid::nil(),
                    },
                    center_mm: [6., 0., 0.],
                    rotation_deg: [0.; 3],
                },
                primary_bytes: primary.len(),
            },
        )
        .ok()
        .unwrap();
        let (_, report) = checked(&union, MAX_RESULT_FACES).ok().unwrap();
        assert_eq!(report.dimensions, [15., 10., 10.]);
        assert!((report.solid_volume.unwrap() - 1320.).abs() < 1e-6);
    }

    #[test]
    fn separates_disconnected_components_in_geometric_order() {
        let large = Manifold::cube(Vec3::new(10., 10., 10.), true);
        let small = Manifold::cube(Vec3::new(2., 2., 2.), true).translate(Vec3::new(-8., 0., 0.));
        let source = glb_fixture(&large.union(&small));
        for (index, dims, volume) in [(1, [2.; 3], 8.), (2, [10.; 3], 1000.)] {
            let output = calculate(&source, Work::ExtractComponent(index))
                .ok()
                .unwrap();
            let (_, report) = checked(&output, MAX_RESULT_FACES).ok().unwrap();
            assert_eq!(report.dimensions, dims);
            assert!((report.solid_volume.unwrap() - volume).abs() < 1e-8);
        }
        assert!(calculate(&source, Work::ExtractComponent(3)).is_err());
    }

    #[test]
    fn drills_a_closed_through_hole() {
        let output = calculate(
            &source(),
            Edit {
                operation: Operation::Subtract,
                tool: Tool::Cylinder {
                    diameter_mm: 4.,
                    height_mm: 14.,
                },
                center_mm: [0.; 3],
                rotation_deg: [90., 0., 0.],
            },
        )
        .ok()
        .unwrap();
        let (_, report) = checked(&output, MAX_RESULT_FACES).ok().unwrap();
        let polygon_area = 64. * 2. * (std::f64::consts::TAU / 64.).sin();
        assert!((report.solid_volume.unwrap() - (1000. - polygon_area * 10.)).abs() < 1e-4);
        assert_eq!(report.dimensions, [10.; 3]);
    }

    #[test]
    fn refuses_open_and_over_budget_meshes_and_non_intersecting_tools() {
        let source = source();
        let (mut triangles, _) = checked(&source, MAX_SOURCE_FACES).ok().unwrap();
        let over_budget = triangles
            .iter()
            .copied()
            .cycle()
            .take(MAX_SOURCE_FACES + 1)
            .collect();
        assert!(
            calculate(
                &encode_glb(&over_budget).ok().unwrap(),
                edit(Operation::Union)
            )
            .is_err()
        );
        triangles.pop();
        assert!(
            calculate(
                &encode_glb(&triangles).ok().unwrap(),
                edit(Operation::Union)
            )
            .is_err()
        );
        assert!(
            calculate(
                &source,
                Edit {
                    center_mm: [100.; 3],
                    ..edit(Operation::Union)
                }
            )
            .is_err()
        );
    }
}

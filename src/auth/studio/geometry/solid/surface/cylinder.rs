use super::*;
use std::f64::consts::{FRAC_PI_4, TAU};

const GEOMETRY_TOLERANCE: f64 = 0.001;
const EDGE_CLEARANCE: f64 = 1.5;
const OVERLAP: f64 = 0.25;

struct Cylinder {
    axis: usize,
    center: [f64; 2],
    low: f64,
    high: f64,
    radius: f64,
    first_angle: f64,
    step: f64,
}

impl Cylinder {
    fn detect(source: &Manifold, triangles: &Triangles, axis: usize) -> Option<Self> {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for p in triangles.iter().flatten() {
            for a in 0..3 {
                low[a] = low[a].min(p[a]);
                high[a] = high[a].max(p[a]);
            }
        }
        let center = [(low[u] + high[u]) / 2., (low[v] + high[v]) / 2.];
        let radius = (high[u] - low[u]) / 2.;
        if !(6. ..=100.).contains(&radius)
            || high[axis] - low[axis] < 6.
            || ((high[v] - low[v]) / 2. - radius).abs() > GEOMETRY_TOLERANCE
        {
            return None;
        }
        // Accept only a regular prism with corresponding cap rings and matching
        // solid volume. This rejects tapered, hollow and arbitrary curved meshes.
        let mut rings = [Vec::new(), Vec::new()];
        for p in triangles.iter().flatten() {
            let ring = if (p[axis] - low[axis]).abs() <= GEOMETRY_TOLERANCE {
                &mut rings[0]
            } else if (p[axis] - high[axis]).abs() <= GEOMETRY_TOLERANCE {
                &mut rings[1]
            } else {
                return None;
            };
            let position = [p[u] - center[0], p[v] - center[1]];
            if (position[0].hypot(position[1]) - radius).abs() > GEOMETRY_TOLERANCE {
                return None;
            }
            ring.push(position[1].atan2(position[0]).rem_euclid(TAU));
        }
        for ring in &mut rings {
            ring.sort_by(f64::total_cmp);
            ring.dedup_by(|a, b| (*a - *b).abs() * radius <= GEOMETRY_TOLERANCE);
            if ring.len() > 1
                && (ring[0] + TAU - ring[ring.len() - 1]) * radius <= GEOMETRY_TOLERANCE
            {
                ring.pop();
            }
        }
        let [lower, upper] = rings;
        if !(32..=128).contains(&lower.len()) || lower.len() != upper.len() {
            return None;
        }
        let step = TAU / lower.len() as f64;
        let first_angle = lower[0];
        let valid = lower.iter().enumerate().all(|(i, angle)| {
            (*angle - first_angle - i as f64 * step).abs() * radius <= GEOMETRY_TOLERANCE
        }) && upper.iter().all(|angle| {
            let offset = (*angle - first_angle) / step;
            (offset - offset.round()).abs() * step * radius <= GEOMETRY_TOLERANCE
        });
        let volume =
            lower.len() as f64 * radius * radius * step.sin() * (high[axis] - low[axis]) / 2.;
        if !valid || (source.volume() - volume).abs() > volume * 0.0001 {
            return None;
        }
        Some(Self {
            axis,
            center,
            low: low[axis],
            high: high[axis],
            radius,
            first_angle,
            step,
        })
    }

    fn surface_radius(&self, angle: f64) -> f64 {
        let from_mid = (angle - self.first_angle).rem_euclid(self.step) - self.step / 2.;
        self.radius * (self.step / 2.).cos() / from_mid.cos()
    }
}

pub(super) fn modify(
    source: &Manifold,
    triangles: &Triangles,
    placement: Placement,
    raised: bool,
    depth: f64,
    artwork: Artwork,
) -> Result<(Manifold, f64)> {
    let cylinder = (0..3)
        .find_map(|axis| {
            (placement.outward_normal[axis].abs() < 0.0001)
                .then(|| Cylinder::detect(source, triangles, axis))
                .flatten()
        })
        .ok_or(REJECTED)?;
    let axis = cylinder.axis;
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let point = placement.point_mm;
    let angle = (point[v] - cylinder.center[1]).atan2(point[u] - cylinder.center[0]);
    let axial = point[axis];
    let (sin, cos) = placement.rotation_deg.to_radians().sin_cos();
    let half_arc = (artwork.width * cos.abs() + artwork.height * sin.abs()) / 2.;
    let half_axial = (artwork.width * sin.abs() + artwork.height * cos.abs()) / 2.;
    if depth > 3.
        || depth + EDGE_CLEARANCE > cylinder.radius / 2.
        || half_arc / cylinder.radius > FRAC_PI_4
        || axial - half_axial < cylinder.low + EDGE_CLEARANCE
        || axial + half_axial > cylinder.high - EDGE_CLEARANCE
        || placement.outward_normal[u] * angle.cos() + placement.outward_normal[v] * angle.sin()
            < 0.99
    {
        return Err(REJECTED);
    }

    let pitch = (cylinder.radius * cylinder.step / 2.).clamp(0.4, 1.);
    let start = if raised { -OVERLAP } else { -depth };
    let flat = Manifold::extrude(&artwork.polygons, depth + OVERLAP, 0, 0., Vec2::new(1., 1.))
        .translate(Vec3::new(0., 0., start));
    if !positive(&flat)
        || (artwork.area * 2. + (artwork.width + artwork.height) * 4. * depth) / pitch.powi(2)
            > 6500.
    {
        return Err(REJECTED);
    }
    let refined = flat.refine_to_length(pitch);
    if refined.num_tri() > MAX_RESULT_FACES {
        return Err(REJECTED);
    }
    let tool = refined.warp(|p| {
        let x = p.x * cos - p.y * sin;
        let y = p.x * sin + p.y * cos;
        let a = angle + x / cylinder.radius;
        let r = cylinder.surface_radius(a) + p.z;
        let mut out = [0.; 3];
        out[axis] = axial + y;
        out[u] = cylinder.center[0] + r * a.cos();
        out[v] = cylinder.center[1] + r * a.sin();
        *p = Vec3::new(out[0], out[1], out[2]);
    });
    if !positive(&tool) {
        return Err(REJECTED);
    }
    let mut change = 0.;
    for component in tool.decompose() {
        let overlap = source.intersection(&component);
        if !positive(&overlap)
            || overlap.volume() < component.volume() * 0.025
            || component.volume() - overlap.volume() < component.volume() * 0.025
        {
            return Err(REJECTED);
        }
        change += if raised {
            component.volume() - overlap.volume()
        } else {
            overlap.volume()
        };
    }
    if !(0.75..=1.25).contains(&(change / (artwork.area * depth))) {
        return Err(REJECTED);
    }
    let (raw, expected) = if raised {
        (source.union(&tool), source.volume() + change)
    } else {
        (source.difference(&tool), source.volume() - change)
    };
    if !positive(&raw) || (raw.volume() - expected).abs() > source.volume() * 1e-8 {
        return Err(REJECTED);
    }
    // Boolean seams may contain sub-precision vertices at facet boundaries.
    // Rebuild at the export precision, then let the worker revalidate the mesh.
    let simplified = raw.set_tolerance(0.001);
    let exported = simplified.get_mesh_gl64(-1);
    for precision in [100_000., 10_000., 1_000.] {
        let vertices = exported
            .vert_properties
            .chunks_exact(exported.num_prop as usize)
            .map(|point| {
                [point[0], point[1], point[2]]
                    .map(|axis| ((axis * precision).round() / precision) as f32 as f64)
            })
            .collect::<Vec<_>>();
        let triangles = exported
            .tri_verts
            .as_chunks::<3>()
            .0
            .iter()
            .map(|face| face.map(|index| vertices[index as usize]))
            .filter(|[a, b, c]| {
                let vector = |p: &Point| Vec3::new(p[0] - a[0], p[1] - a[1], p[2] - a[2]);
                length(cross(vector(b), vector(c))) > 0.
            })
            .collect();
        let result = mesh(&triangles);
        let actual = result.volume();
        if positive(&result)
            && (actual - expected).abs() <= change * 0.005
            && portable_curved_mesh(&result)
        {
            return Ok((result, actual));
        }
    }
    Err(REJECTED)
}

fn portable_curved_mesh(result: &Manifold) -> bool {
    if result.num_tri() > MAX_RESULT_FACES || result.decompose().len() != 1 {
        return false;
    }
    encode_solid(result)
        .and_then(|bytes| checked(&bytes, MAX_RESULT_FACES))
        .is_ok()
}

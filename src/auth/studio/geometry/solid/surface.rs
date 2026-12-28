use super::*;
use manifold_rust::linalg::{Mat3x4, Vec2, cross, dot, length};
use manifold_rust::{cross_section::CrossSection, types::Polygons};

mod cylinder;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Placement {
    point_mm: Point,
    outward_normal: Point,
    rotation_deg: f64,
}

#[derive(Deserialize, Serialize)]
pub(super) struct SurfaceEdit {
    pub(super) placement: Placement,
    pub(super) raised: bool,
    pub(super) pitch: f64,
    pub(super) depth: f64,
    pub(super) mask: Vec<Vec<bool>>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct ContourEdit {
    pub(super) placement: Placement,
    pub(super) raised: bool,
    pub(super) depth: f64,
    pub(super) rings: super::super::font_outline::Rings,
}

struct Artwork {
    polygons: Polygons,
    width: f64,
    height: f64,
    area: f64,
}

impl Placement {
    fn frame(&self) -> Result<Mat3x4> {
        let Placement {
            point_mm: [x, y, z],
            outward_normal: [nx, ny, nz],
            rotation_deg,
        } = *self;
        let normal = Vec3::new(nx, ny, nz);
        let norm = length(normal);
        if [x, y, z].iter().any(|v| !(-20_000. ..=20_000.).contains(v))
            || !(0.99..=1.01).contains(&norm)
            || !(-360. ..=360.).contains(&rotation_deg)
        {
            return Err(REJECTED);
        }
        let normal = normal / norm;
        let up = if ny.abs() > 0.9 {
            Vec3::new(0., 0., -1.)
        } else {
            Vec3::new(0., 1., 0.)
        };
        let right = cross(up, normal);
        let right = right / length(right);
        let up = cross(normal, right);
        let (sin, cos) = rotation_deg.to_radians().sin_cos();
        Ok(Mat3x4::from_cols(
            right * cos + up * sin,
            up * cos - right * sin,
            normal,
            Vec3::new(x, y, z),
        ))
    }
}

impl SurfaceEdit {
    pub(super) fn modify(
        self,
        source: &Manifold,
        triangles: &Triangles,
    ) -> Result<(Manifold, f64)> {
        let cols = self.mask.first().map_or(0, Vec::len);
        let rows = self.mask.len();
        if !(1..=95).contains(&cols)
            || !(1..=24).contains(&rows)
            || self.mask.iter().any(|row| row.len() != cols)
            || !(2. ..=15.).contains(&self.pitch)
            || !(0.6..=5.).contains(&self.depth)
        {
            return Err(REJECTED);
        }
        let pitch = self.pitch;
        let width = (cols as f64 - 0.25) * pitch;
        let height = (rows as f64 - 0.25) * pitch;
        let polygons = self
            .mask
            .iter()
            .enumerate()
            .flat_map(|(y, row)| {
                row.iter()
                    .enumerate()
                    .filter(|&(_, &marked)| marked)
                    .map(move |(x, _)| {
                        let x = x as f64 * pitch - width / 2.;
                        let y = height / 2. - y as f64 * pitch;
                        let dot = pitch * 0.75;
                        vec![
                            Vec2::new(x, y - dot),
                            Vec2::new(x + dot, y - dot),
                            Vec2::new(x + dot, y),
                            Vec2::new(x, y),
                        ]
                    })
            })
            .collect::<Vec<_>>();
        if polygons.is_empty() || polygons.len() > 180 {
            return Err(REJECTED);
        }
        let area = polygons.len() as f64 * (pitch * 0.75).powi(2);
        modify(
            source,
            triangles,
            self.placement,
            self.raised,
            self.depth,
            Artwork {
                polygons,
                width,
                height,
                area,
            },
        )
    }
}

impl ContourEdit {
    pub(super) fn modify(
        self,
        source: &Manifold,
        triangles: &Triangles,
    ) -> Result<(Manifold, f64)> {
        if !(0.6..=5.).contains(&self.depth)
            || self.rings.is_empty()
            || self.rings.iter().map(Vec::len).sum::<usize>() > 2000
        {
            return Err(REJECTED);
        }
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for ring in &self.rings {
            if ring.len() < 3 {
                return Err(REJECTED);
            }
            for point in ring {
                for axis in 0..2 {
                    if !(-2000. ..=2000.).contains(&point[axis]) {
                        return Err(REJECTED);
                    }
                    low[axis] = low[axis].min(point[axis]);
                    high[axis] = high[axis].max(point[axis]);
                }
            }
        }
        let [width, height] = std::array::from_fn(|axis| high[axis] - low[axis]);
        let [x, y] = std::array::from_fn(|axis| (high[axis] + low[axis]) / 2.);
        let section = CrossSection::new(
            self.rings
                .into_iter()
                .map(|ring| {
                    ring.into_iter()
                        .map(|[px, py]| Vec2::new(px - x, py - y))
                        .collect()
                })
                .collect(),
        );
        let area = section.area();
        if area < 0.25
            || section.num_vert() > 2000
            || section
                .decompose()
                .iter()
                .any(|part| part.offset(-0.25).is_empty())
        {
            return Err(REJECTED);
        }
        let polygons = section.to_polygons();
        modify(
            source,
            triangles,
            self.placement,
            self.raised,
            self.depth,
            Artwork {
                polygons,
                width,
                height,
                area,
            },
        )
    }
}

fn modify(
    source: &Manifold,
    triangles: &Triangles,
    placement: Placement,
    raised: bool,
    depth: f64,
    artwork: Artwork,
) -> Result<(Manifold, f64)> {
    let Artwork { width, height, .. } = &artwork;
    // Require a picked point on a real outward-facing triangle.
    let frame = placement.frame()?;
    let coords = |[x, y, z]: Point| Vec3::new(x, y, z);
    if !triangles.iter().any(|triangle| {
        let [a, b, c] = triangle.map(coords);
        let n = cross(b - a, c - a);
        let norm = length(n);
        dot(n, frame.z) >= norm * 0.99999
            && dot(frame.w - a, frame.z).abs() <= 0.0001
            && [(a, b), (b, c), (c, a)]
                .into_iter()
                .all(|(p, q)| dot(cross(q - p, frame.w - p), frame.z) >= -norm * 1e-6)
    }) {
        return Err(REJECTED);
    }

    // Verify solid backing and clear space over the entire artwork footprint,
    // including 1.5 mm at the edges and behind an engraving.
    let tolerance_mm = 0.0002;
    let inside = if raised { 1.5 } else { depth + 1.5 };
    let outside = if raised { depth } else { 0.2 };
    let slab = |bottom, top| {
        Manifold::cube(Vec3::new(width + 3., height + 3., top - bottom), true)
            .translate(Vec3::new(0., 0., (bottom + top) / 2.))
            .transform(&frame)
    };
    let interior = slab(-inside, -tolerance_mm);
    let exterior = slab(tolerance_mm, outside);
    let full = interior.intersection(source);
    let clear = exterior.intersection(source);
    if full.status() != KernelError::NoError
        || clear.status() != KernelError::NoError
        || (full.volume() - interior.volume()).abs() > interior.volume() * 1e-8
        || clear.volume().abs() > 1e-6
    {
        return cylinder::modify(source, triangles, placement, raised, depth, artwork);
    }

    let overlap = 0.1;
    let start = if raised { -overlap } else { -depth };
    let tool = Manifold::extrude(&artwork.polygons, depth + overlap, 0, 0., Vec2::new(1., 1.))
        .translate(Vec3::new(0., 0., start))
        .transform(&frame);
    if !positive(&tool) {
        return Err(REJECTED);
    }
    let change = artwork.area * depth;
    let (result, expected) = if raised {
        (source.union(&tool), source.volume() + change)
    } else {
        (source.difference(&tool), source.volume() - change)
    };
    Ok((result, expected))
}

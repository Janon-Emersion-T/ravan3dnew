use super::*;

const MAX_SAMPLES: usize = 128;
const RAY_EPSILON: f64 = 1e-7;

#[derive(Serialize, Deserialize)]
pub(in crate::auth::studio) struct Report {
    pub sampled_min_mm: Option<f64>,
    pub threshold_mm: f64,
    pub attempted: usize,
    pub measured: usize,
    pub boundary_shells: usize,
    pub thinner_than_threshold: usize,
    pub thin_locations_mm: Vec<[f64; 3]>,
    pub review_required: bool,
}

struct Face {
    points: [Point; 3],
    normal: Point,
    center: Point,
}

impl Face {
    fn measure(&self, origin: Point, direction: Point, nearest: f64) -> Option<f64> {
        let [a, b, c] = self.points;
        let ab = delta(b, a);
        let ac = delta(c, a);
        let p = cross(direction, ac);
        let determinant = dot(ab, p);
        if determinant.abs() <= RAY_EPSILON {
            return None;
        }
        let inv = 1. / determinant;
        let offset = delta(origin, a);
        let u = dot(offset, p) * inv;
        let q = cross(offset, ab);
        let v = dot(direction, q) * inv;
        let distance = dot(ac, q) * inv;
        (u >= -RAY_EPSILON
            && v >= -RAY_EPSILON
            && u + v <= 1. + RAY_EPSILON
            && distance > RAY_EPSILON
            && distance < nearest)
            .then_some(distance)
    }
}

struct Bounds {
    min: Point,
    max: Point,
}

impl Bounds {
    fn for_faces(faces: &[Face]) -> Self {
        let mut bounds = Self {
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
        };
        for point in faces.iter().flat_map(|face| &face.points) {
            for (axis, value) in point.iter().copied().enumerate() {
                bounds.min[axis] = bounds.min[axis].min(value);
                bounds.max[axis] = bounds.max[axis].max(value);
            }
        }
        bounds
    }

    fn intersect(&self, origin: Point, direction: Point, mut far: f64) -> Option<f64> {
        let mut near: f64 = 0.;
        for axis in 0..3 {
            let low = self.min[axis] - origin[axis];
            let high = self.max[axis] - origin[axis];
            if direction[axis].abs() <= RAY_EPSILON {
                if low > RAY_EPSILON || high < -RAY_EPSILON {
                    return None;
                }
                continue;
            }
            let a = low / direction[axis];
            let b = high / direction[axis];
            near = near.max(a.min(b) - RAY_EPSILON);
            far = far.min(a.max(b) + RAY_EPSILON);
            if far < near {
                return None;
            }
        }
        Some(near)
    }
}

enum Tree<'a> {
    Leaf(Bounds, &'a [Face]),
    Branch(Bounds, Box<Tree<'a>>, Box<Tree<'a>>),
}

impl<'a> Tree<'a> {
    fn build(faces: &'a mut [Face]) -> Self {
        let bounds = Bounds::for_faces(faces);
        if faces.len() <= 8 {
            return Self::Leaf(bounds, faces);
        }
        let wider = |axis: usize| bounds.max[axis] - bounds.min[axis];
        let axis = (0..3)
            .max_by(|&a, &b| wider(a).total_cmp(&wider(b)))
            .unwrap_or(0);
        let midpoint = faces.len() / 2;
        faces.select_nth_unstable_by(midpoint, |a, b| a.center[axis].total_cmp(&b.center[axis]));
        let (left, right) = faces.split_at_mut(midpoint);
        Self::Branch(
            bounds,
            Box::new(Self::build(left)),
            Box::new(Self::build(right)),
        )
    }

    fn bounds(&self) -> &Bounds {
        match self {
            Self::Leaf(bounds, _) | Self::Branch(bounds, ..) => bounds,
        }
    }

    fn trace(&self, origin: Point, direction: Point, hit: &mut Hit) {
        if self
            .bounds()
            .intersect(origin, direction, hit.distance)
            .is_none()
        {
            return;
        }
        match self {
            Self::Leaf(_, faces) => {
                for face in *faces {
                    if let Some(distance) = face.measure(origin, direction, hit.distance) {
                        *hit = Hit {
                            distance,
                            normal: face.normal,
                        };
                    }
                }
            }
            Self::Branch(_, left, right) => {
                let left_distance = left
                    .bounds()
                    .intersect(origin, direction, hit.distance)
                    .unwrap_or(f64::INFINITY);
                let right_distance = right
                    .bounds()
                    .intersect(origin, direction, hit.distance)
                    .unwrap_or(f64::INFINITY);
                let (first, second) = if left_distance <= right_distance {
                    (left, right)
                } else {
                    (right, left)
                };
                first.trace(origin, direction, hit);
                second.trace(origin, direction, hit);
            }
        }
    }
}

struct Hit {
    distance: f64,
    normal: Point,
}

pub(super) fn sample(
    triangles: &Triangles,
    threshold: f64,
    boundary_shells: usize,
) -> Result<Report> {
    if !(0.05..=100.).contains(&threshold) {
        return Err(REJECTED);
    }
    let mut faces = triangles
        .iter()
        .map(|&points| {
            let [a, b, c] = points;
            let n = cross(delta(b, a), delta(c, a));
            let magnitude = dot(n, n).sqrt();
            Face {
                points,
                normal: n.map(|value| value / magnitude),
                center: std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.),
            }
        })
        .collect::<Vec<_>>();
    faces.sort_unstable_by(|a, b| {
        a.center[0]
            .total_cmp(&b.center[0])
            .then(a.center[1].total_cmp(&b.center[1]))
            .then(a.center[2].total_cmp(&b.center[2]))
    });
    let attempted = MAX_SAMPLES.min(faces.len());
    let positions = (0..attempted)
        .map(|index| {
            let face = &faces[index * faces.len() / attempted];
            (face.center, face.normal.map(|n| -n))
        })
        .collect::<Vec<_>>();
    let tree = Tree::build(&mut faces);
    let mut report = Report {
        sampled_min_mm: None,
        threshold_mm: threshold,
        attempted,
        measured: 0,
        boundary_shells,
        thinner_than_threshold: 0,
        thin_locations_mm: Vec::new(),
        review_required: true,
    };
    for (center, direction) in positions {
        let origin = std::array::from_fn(|axis| center[axis] + direction[axis] * RAY_EPSILON * 4.);
        let mut hit = Hit {
            distance: f64::INFINITY,
            normal: [0.; 3],
        };
        tree.trace(origin, direction, &mut hit);
        if !hit.distance.is_finite() || dot(hit.normal, direction) < 0.15 {
            continue;
        }
        let distance = hit.distance + RAY_EPSILON * 4.;
        report.sampled_min_mm = Some(
            report
                .sampled_min_mm
                .map_or(distance, |min| min.min(distance)),
        );
        report.measured += 1;
        if distance < threshold {
            report.thinner_than_threshold += 1;
            if report.thin_locations_mm.len() < 24 {
                report.thin_locations_mm.push(center);
            }
        }
    }
    report.review_required = boundary_shells != 1
        || report.measured * 4 < report.attempted * 3
        || report.thinner_than_threshold > 0;
    Ok(report)
}

use super::*;

const MAX_FACES: usize = 10_000;
const MAX_CANDIDATES: usize = 300_000;
const TOLERANCE: f64 = 1e-10;

struct Face {
    points: [Point; 3],
    min: Point,
    max: Point,
    unit_normal: Point,
}

impl Face {
    fn normalized(points: [Point; 3], origin: Point, scale: f64) -> Option<Self> {
        let points = points.map(|point| delta(point, origin).map(|axis| axis / scale));
        let normal = cross(delta(points[1], points[0]), delta(points[2], points[0]));
        let length = dot(normal, normal).sqrt();
        if length <= TOLERANCE {
            return None;
        }
        let bounds = |reduce: fn(f64, f64) -> f64| {
            std::array::from_fn(|axis| {
                reduce(reduce(points[0][axis], points[1][axis]), points[2][axis])
            })
        };
        Some(Self {
            points,
            min: bounds(f64::min),
            max: bounds(f64::max),
            unit_normal: normal.map(|axis| axis / length),
        })
    }

    fn pierced_by(&self, other: &Self) -> bool {
        let distances = other
            .points
            .map(|point| dot(delta(point, self.points[0]), self.unit_normal));
        for (first, next) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (distances[first], distances[next]);
            if !((a > TOLERANCE && b < -TOLERANCE) || (a < -TOLERANCE && b > TOLERANCE)) {
                continue;
            }
            let fraction = a / (a - b);
            let point = std::array::from_fn(|axis| {
                other.points[first][axis]
                    + fraction * (other.points[next][axis] - other.points[first][axis])
            });
            let inside = [(0, 1), (1, 2), (2, 0)].into_iter().all(|(i, j)| {
                let direction = delta(self.points[j], self.points[i]);
                let offset = delta(point, self.points[i]);
                let edge_length = dot(direction, direction).sqrt();
                dot(cross(direction, offset), self.unit_normal) > TOLERANCE * edge_length
            });
            if inside {
                return true;
            }
        }
        false
    }
}

// Strict edge-through-face crossings. Coplanar overlap, tangency, and border contacts
// are outside this diagnostic. None means the size or work budget was exceeded.
pub(super) fn crossing(triangles: &Triangles, origin: Point, dimensions: Point) -> Option<bool> {
    let span = dimensions.into_iter().fold(0_f64, f64::max);
    if triangles.len() > MAX_FACES || !span.is_finite() || span <= 0. {
        return None;
    }
    let mut faces = triangles
        .iter()
        .filter_map(|&triangle| Face::normalized(triangle, origin, span))
        .collect::<Vec<_>>();
    if faces.len() != triangles.len() {
        return None;
    }
    faces.sort_unstable_by(|a, b| a.min[0].total_cmp(&b.min[0]));
    let mut budget = MAX_CANDIDATES;
    for (index, first) in faces.iter().enumerate() {
        for second in &faces[index + 1..] {
            if second.min[0] > first.max[0] + TOLERANCE {
                break;
            }
            budget = budget.checked_sub(1)?;
            if [1, 2].into_iter().any(|axis| {
                first.min[axis] > second.max[axis] + TOLERANCE
                    || second.min[axis] > first.max[axis] + TOLERANCE
            }) {
                continue;
            }
            if first.pierced_by(second) || second.pierced_by(first) {
                return Some(true);
            }
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossings_exclude_shared_edges_and_bound_work() {
        let a = [[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]];
        let touching = [[0., 0., 0.], [2., 0., 0.], [0., 0., 2.]];
        let crosses = [[0.5, 0.5, -1.], [0.5, 0.5, 1.], [0.5, 1.5, 1.]];
        assert_eq!(crossing(&vec![a, touching], [0.; 3], [2.; 3]), Some(false));
        assert_eq!(crossing(&vec![a, crosses], [0.; 3], [2.; 3]), Some(true));
        assert_eq!(crossing(&vec![a; MAX_FACES + 1], [0.; 3], [2.; 3]), None);
        assert_eq!(crossing(&vec![a; 1000], [0.; 3], [2.; 3]), None);
    }
}

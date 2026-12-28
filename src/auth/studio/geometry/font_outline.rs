use super::*;
use ttf_parser::{Face, OutlineBuilder};

type Coordinate = [f64; 2];
pub(super) type Rings = Vec<Vec<Coordinate>>;
const MAX_POINTS: usize = 2000;
const INVALID_TEXT: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "This typeface and text do not have supported printable outlines at the requested size.",
);

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Text {
    pub(in crate::auth::studio) font: Uuid,
    content: String,
    size_mm: f64,
    spacing_mm: f64,
    alignment: Alignment,
    raised: bool,
    depth_mm: f64,
    surface: solid::SurfacePlacement,
}

#[derive(Default)]
struct Builder {
    rings: Rings,
    ring: Vec<Coordinate>,
    position: Coordinate,
    scale: f64,
    count: usize,
    invalid: bool,
}

impl Builder {
    fn add(&mut self, point: Coordinate) {
        self.position = point;
        if self.ring.last() == Some(&point) {
            return;
        }
        if self.count == MAX_POINTS {
            self.invalid = true;
            return;
        }
        self.count += 1;
        self.ring.push(point);
    }

    fn coord(&self, x: f32, y: f32) -> Coordinate {
        [f64::from(x) * self.scale, f64::from(y) * self.scale]
    }
}

fn mix(a: Coordinate, b: Coordinate, t: f64) -> Coordinate {
    std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * t)
}

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.invalid |= !self.ring.is_empty();
        self.add(self.coord(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add(self.coord(x, y));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let start = self.position;
        let control = self.coord(x1, y1);
        let end = self.coord(x, y);
        for step in 1..=8 {
            let t = f64::from(step) / 8.;
            self.add(mix(mix(start, control, t), mix(control, end, t), t));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let start = self.position;
        let a = self.coord(x1, y1);
        let b = self.coord(x2, y2);
        let end = self.coord(x, y);
        for step in 1..=12 {
            let t = f64::from(step) / 12.;
            let middle = mix(a, b, t);
            self.add(mix(
                mix(mix(start, a, t), middle, t),
                mix(middle, mix(b, end, t), t),
                t,
            ));
        }
    }

    fn close(&mut self) {
        if self.ring.first() == self.ring.last() {
            self.ring.pop();
        }
        if self.ring.len() < 3 {
            self.invalid = true;
        } else {
            self.rings.push(std::mem::take(&mut self.ring));
        }
    }
}

fn supported(c: char) -> bool {
    c == ' '
        || c.is_ascii_graphic()
        || (c.is_alphabetic() && matches!(c, '\u{00c0}'..='\u{024f}' | '\u{0370}'..='\u{052f}'))
}

fn outlines(face: &Face<'_>, edit: &Text) -> Result<Rings> {
    let lines = edit.content.trim().lines().collect::<Vec<_>>();
    if lines.is_empty()
        || lines.len() > 3
        || edit.content.chars().count() > 32
        || !(4. ..=40.).contains(&edit.size_mm)
        || !(0. ..=8.).contains(&edit.spacing_mm)
        || !(0.6..=5.).contains(&edit.depth_mm)
    {
        return Err(INVALID_TEXT);
    }
    let scale = edit.size_mm / f64::from(face.units_per_em());
    let line_height = (f64::from(face.ascender()) - f64::from(face.descender())
        + f64::from(face.line_gap()))
    .max(f64::from(face.units_per_em()))
        * scale;
    let mut result = Vec::new();
    let mut points = 0;
    for (line_number, line) in lines.iter().enumerate() {
        let mut line_rings = Vec::new();
        let mut advance = 0.;
        for c in line.trim().chars() {
            if !supported(c) {
                return Err(INVALID_TEXT);
            }
            let glyph = face.glyph_index(c).ok_or(INVALID_TEXT)?;
            if c != ' ' {
                let mut builder = Builder {
                    scale,
                    ..Builder::default()
                };
                if face.outline_glyph(glyph, &mut builder).is_none()
                    || builder.invalid
                    || !builder.ring.is_empty()
                    || builder.rings.is_empty()
                {
                    return Err(INVALID_TEXT);
                }
                points += builder.count;
                if points > MAX_POINTS {
                    return Err(INVALID_TEXT);
                }
                let signed_area = |ring: &[Coordinate]| {
                    ring.iter()
                        .zip(ring.iter().cycle().skip(1))
                        .map(|([x, y], [next_x, next_y])| x * next_y - y * next_x)
                        .sum::<f64>()
                };
                let outer = builder
                    .rings
                    .iter()
                    .map(|ring| signed_area(ring))
                    .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .ok_or(INVALID_TEXT)?;
                if outer.abs() < 1e-8 {
                    return Err(INVALID_TEXT);
                }
                for mut ring in builder.rings {
                    if outer < 0. {
                        ring.reverse();
                    }
                    for point in &mut ring {
                        point[0] += advance;
                    }
                    line_rings.push(ring);
                }
            }
            advance += f64::from(face.glyph_hor_advance(glyph).ok_or(INVALID_TEXT)?) * scale
                + edit.spacing_mm;
        }
        let width = (advance - edit.spacing_mm).max(0.);
        let shift = match edit.alignment {
            Alignment::Left => 0.,
            Alignment::Center => width / 2.,
            Alignment::Right => width,
        };
        for mut ring in line_rings {
            for point in &mut ring {
                point[0] -= shift;
                point[1] -= line_height * line_number as f64;
            }
            result.push(ring);
        }
    }
    if result.is_empty() {
        return Err(INVALID_TEXT);
    }
    Ok(result)
}

pub(in crate::auth::studio) fn apply(
    source: &[u8],
    units: &str,
    font: &[u8],
    edit: &Text,
) -> Result<(Vec<u8>, Geometry)> {
    let face = super::super::fonts::face(font)?;
    let rings = outlines(&face, edit)?;
    solid::apply_contours(
        source,
        units,
        edit.surface,
        edit.raised,
        edit.depth_mm,
        rings,
    )
}

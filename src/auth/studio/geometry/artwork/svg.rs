use super::*;
use svgtypes::{NumberListParser, SimplePathSegment, SimplifyingPathParser};

const NAMESPACE: &str = "http://www.w3.org/2000/svg";
const MAX_NODES: usize = 48;

pub(super) fn parse(bytes: &[u8]) -> Result<Polygons> {
    let xml = std::str::from_utf8(bytes).map_err(|_| UNSUPPORTED)?;
    let document = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 160,
        },
    )
    .map_err(|_| UNSUPPORTED)?;
    let root = document.root_element();
    if !root.has_tag_name("svg") || root.tag_name().namespace() != Some(NAMESPACE) {
        return Err(UNSUPPORTED);
    }
    let mut shapes = Vec::new();
    let mut total = 0;
    for node in document.descendants() {
        if node.is_pi()
            || node
                .text()
                .is_some_and(|text| node.is_text() && !text.trim().is_empty())
        {
            return Err(UNSUPPORTED);
        }
        if !node.is_element() {
            continue;
        }
        if node.tag_name().namespace() != Some(NAMESPACE) || shapes.len() >= MAX_NODES {
            return Err(UNSUPPORTED);
        }
        let mut allowed = match node.tag_name().name() {
            "svg" if node == root => vec!["viewBox", "width", "height", "version"],
            "g" => vec![],
            "path" => vec!["d"],
            "polygon" => vec!["points"],
            "rect" => vec!["x", "y", "width", "height"],
            "circle" => vec!["cx", "cy", "r"],
            "ellipse" => vec!["cx", "cy", "rx", "ry"],
            _ => return Err(UNSUPPORTED),
        };
        allowed.extend(["id", "fill", "fill-rule"]);
        if node.attributes().any(|attribute| {
            attribute.namespace().is_some() || !allowed.contains(&attribute.name())
        }) || node
            .attribute("fill")
            .is_some_and(|fill| !matches!(fill, "black" | "#000" | "#000000"))
            || node
                .attribute("fill-rule")
                .is_some_and(|rule| !matches!(rule, "nonzero" | "evenodd"))
        {
            return Err(UNSUPPORTED);
        }
        let read = |attribute, default: Option<f64>| {
            node.attribute(attribute)
                .map(|value| value.parse::<f64>().map_err(|_| UNSUPPORTED))
                .transpose()?
                .or(default)
                .filter(|value| (-1000. ..=1000.).contains(value))
                .ok_or(UNSUPPORTED)
        };
        let rings = match node.tag_name().name() {
            "svg" | "g" => continue,
            "path" => path(node.attribute("d").ok_or(UNSUPPORTED)?)?,
            "polygon" => {
                let list = NumberListParser::from(node.attribute("points").ok_or(UNSUPPORTED)?)
                    .take(MAX_POINTS * 2 + 1)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(|_| UNSUPPORTED)?;
                if list.len() % 2 != 0 {
                    return Err(UNSUPPORTED);
                }
                vec![
                    list.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&[x, y]| Vec2::new(x, -y))
                        .collect(),
                ]
            }
            "rect" => {
                let x = read("x", Some(0.))?;
                let y = -read("y", Some(0.))?;
                let w = read("width", None)?;
                let h = read("height", None)?;
                if w <= 0. || h <= 0. {
                    return Err(UNSUPPORTED);
                }
                vec![vec![
                    Vec2::new(x, y),
                    Vec2::new(x + w, y),
                    Vec2::new(x + w, y - h),
                    Vec2::new(x, y - h),
                ]]
            }
            name => {
                let x = read("cx", Some(0.))?;
                let y = read("cy", Some(0.))?;
                let [rx, ry] = if name == "circle" {
                    [read("r", None)?; 2]
                } else {
                    [read("rx", None)?, read("ry", None)?]
                };
                if rx <= 0. || ry <= 0. {
                    return Err(UNSUPPORTED);
                }
                vec![
                    (0..64)
                        .map(|index| {
                            let (sin, cos) =
                                (f64::from(index) * std::f64::consts::TAU / 64.).sin_cos();
                            Vec2::new(x + rx * cos, -y + ry * sin)
                        })
                        .collect(),
                ]
            }
        };
        if node.children().any(|child| child.is_element())
            || rings.is_empty()
            || rings.iter().any(|r| {
                r.len() < 3
                    || r.iter().any(|p| {
                        !(-2000. ..=2000.).contains(&p.x) || !(-2000. ..=2000.).contains(&p.y)
                    })
            })
        {
            return Err(UNSUPPORTED);
        }
        total += rings.iter().map(Vec::len).sum::<usize>();
        if total > MAX_POINTS || rings.len() > 24 {
            return Err(UNSUPPORTED);
        }
        let evenodd = node
            .ancestors()
            .find_map(|parent| parent.attribute("fill-rule"))
            == Some("evenodd");
        let shape = if evenodd {
            rings
                .into_iter()
                .fold(CrossSection::new(Vec::new()), |current, ring| {
                    let next = CrossSection::from_polygon_with_fill_rule(ring, 0);
                    current.difference(&next).union(&next.difference(&current))
                })
        } else {
            let negative = rings
                .iter()
                .map(|ring| ring.iter().copied().rev().collect())
                .collect();
            CrossSection::new(rings).union(&CrossSection::new(negative))
        };
        shapes.push(shape);
    }
    Ok(shapes
        .into_iter()
        .fold(CrossSection::new(Vec::new()), |set, shape| {
            set.union(&shape)
        })
        .to_polygons())
}

fn path(data: &str) -> Result<Polygons> {
    let mut rings = Vec::new();
    let mut ring: Vec<Vec2> = Vec::new();
    let point = |x, y: f64| Vec2::new(x, -y);
    let mix = |a: Vec2, b: Vec2, t: f64| a + (b - a) * t;
    let mut count = 0;
    for command in SimplifyingPathParser::from(data) {
        let start = ring.last().copied();
        let previous = ring.len();
        match command.map_err(|_| UNSUPPORTED)? {
            SimplePathSegment::MoveTo { x, y } if ring.is_empty() => ring.push(point(x, y)),
            SimplePathSegment::LineTo { x, y } if start.is_some() => ring.push(point(x, y)),
            SimplePathSegment::Quadratic { x1, y1, x, y } => {
                let start = start.ok_or(UNSUPPORTED)?;
                let control = point(x1, y1);
                let end = point(x, y);
                for step in 1..=8 {
                    let t = f64::from(step) / 8.;
                    ring.push(mix(mix(start, control, t), mix(control, end, t), t));
                }
            }
            SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let start = start.ok_or(UNSUPPORTED)?;
                let a = point(x1, y1);
                let b = point(x2, y2);
                let end = point(x, y);
                for step in 1..=12 {
                    let t = f64::from(step) / 12.;
                    let middle = mix(a, b, t);
                    ring.push(mix(
                        mix(mix(start, a, t), middle, t),
                        mix(middle, mix(b, end, t), t),
                        t,
                    ));
                }
            }
            SimplePathSegment::ClosePath if ring.len() >= 3 => {
                if ring.first() == ring.last() {
                    ring.pop();
                }
                rings.push(std::mem::take(&mut ring));
            }
            _ => return Err(UNSUPPORTED),
        }
        count += ring.len().saturating_sub(previous);
        if count > MAX_POINTS || rings.len() > 24 {
            return Err(UNSUPPORTED);
        }
    }
    if !ring.is_empty() {
        return Err(UNSUPPORTED);
    }
    Ok(rings)
}

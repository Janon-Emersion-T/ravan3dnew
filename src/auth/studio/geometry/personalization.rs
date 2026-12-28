use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Cursor;

const UNSUPPORTED: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Printable relief requires an approved millimetre rectangular solid with room for the design. Use Professional design for other shapes.",
);
const INVALID_LOGO: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Use a PNG up to 24 by 24 pixels with opaque black artwork and a white or transparent background.",
);

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::auth::studio) enum Relief {
    Raised,
    Recessed,
}

#[derive(Deserialize)]
pub(in crate::auth::studio) struct Text {
    pub text: String,
    #[serde(flatten)]
    placement: Placement,
}

#[derive(Deserialize)]
pub(in crate::auth::studio) struct Logo {
    png_base64: String,
    rights_confirmed: bool,
    quarter_turns: u8,
    #[serde(flatten)]
    placement: Placement,
}

#[derive(Deserialize)]
struct Placement {
    relief: Relief,
    pixel_pitch_mm: f64,
    depth_mm: f64,
    offset_x_mm: f64,
    offset_z_mm: f64,
}

fn glyph(c: u8) -> Option<[u8; 7]> {
    Some(match c {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'B' => [30, 17, 17, 30, 17, 17, 30],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'F' => [31, 16, 16, 30, 16, 16, 16],
        b'G' => [14, 17, 16, 23, 17, 17, 15],
        b'H' => [17, 17, 17, 31, 17, 17, 17],
        b'I' => [31, 4, 4, 4, 4, 4, 31],
        b'J' => [7, 2, 2, 2, 2, 18, 12],
        b'K' => [17, 18, 20, 24, 20, 18, 17],
        b'L' => [16, 16, 16, 16, 16, 16, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'N' => [17, 25, 21, 19, 17, 17, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'P' => [30, 17, 17, 30, 16, 16, 16],
        b'Q' => [14, 17, 17, 17, 21, 18, 13],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'U' => [17, 17, 17, 17, 17, 17, 14],
        b'V' => [17, 17, 17, 17, 17, 10, 4],
        b'W' => [17, 17, 17, 21, 21, 27, 17],
        b'X' => [17, 17, 10, 4, 10, 17, 17],
        b'Y' => [17, 17, 10, 4, 4, 4, 4],
        b'Z' => [31, 1, 2, 4, 8, 16, 31],
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b' ' => [0; 7],
        b'-' => [0, 0, 0, 31, 0, 0, 0],
        _ => return None,
    })
}

fn bounds(mesh: &Triangles) -> (Point, Point) {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for p in mesh.iter().flatten() {
        for axis in 0..3 {
            low[axis] = low[axis].min(p[axis]);
            high[axis] = high[axis].max(p[axis]);
        }
    }
    (low, high)
}

fn rectangular_solid(mesh: &Triangles) -> Result<(Point, Point, f64)> {
    let (low, high) = bounds(mesh);
    let model = analyse(mesh, "mm")?;
    let volume: f64 = model.dimensions.iter().product();
    let [w, h, d] = model.dimensions;
    let area = 2. * (w * h + w * d + h * d);
    let close = |actual: f64, expected: f64| (actual - expected).abs() <= expected * 1e-7;
    if low
        .into_iter()
        .chain(high)
        .any(|v| !v.is_finite() || v.abs() > 10_000.)
        || model.dimensions.iter().any(|&v| v < 1.)
        || model.integrity.as_ref().and_then(|m| m.face_crossing) != Some(false)
        || !model.solid_volume.is_some_and(|v| close(v, volume))
        || !close(model.surface_area, area)
        || mesh.iter().any(|face| {
            !(0..3).any(|axis| {
                [low[axis], high[axis]]
                    .into_iter()
                    .any(|plane| face.iter().all(|p| p[axis] == plane))
            })
        })
    {
        return Err(UNSUPPORTED);
    }
    Ok((low, high, volume))
}

fn grid(low: f64, high: f64, start: f64, count: usize, pitch: f64) -> Vec<f64> {
    let mut grid = vec![low];
    for n in 0..count {
        let start = start + n as f64 * pitch;
        grid.extend([start, start + pitch * 0.75]);
    }
    grid.push(high);
    grid
}

fn surface(
    x: &[f64],
    y: &[f64],
    z: &[f64],
    marked: impl Fn(usize, usize) -> bool,
    raised: bool,
) -> Triangles {
    let solid = |i: usize, j: usize, k: usize| {
        i < x.len() - 1 && j < 2 && k < z.len() - 1 && (j == 0 || marked(i, k) == raised)
    };
    let mut mesh = Vec::new();
    let axes = [x, y, z];
    for i in 0..x.len() - 1 {
        for j in 0..2 {
            for k in 0..z.len() - 1 {
                if !solid(i, j, k) {
                    continue;
                }
                let cell = [i, j, k];
                for axis in 0..3 {
                    for side in 0..2 {
                        let mut neighbor = cell;
                        neighbor[axis] = if side == 0 {
                            cell[axis].wrapping_sub(1)
                        } else {
                            cell[axis] + 1
                        };
                        if solid(neighbor[0], neighbor[1], neighbor[2]) {
                            continue;
                        }
                        let u = (axis + 1) % 3;
                        let v = (axis + 2) % 3;
                        let corner = |du, dv| {
                            let mut vertex = cell;
                            vertex[axis] += side;
                            vertex[u] += du;
                            vertex[v] += dv;
                            std::array::from_fn(|a| axes[a][vertex[a]])
                        };
                        let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
                        mesh.extend(if side == 1 {
                            [[a, b, c], [a, c, d]]
                        } else {
                            [[a, c, b], [a, d, c]]
                        });
                    }
                }
            }
        }
    }
    mesh
}

pub(in crate::auth::studio) fn apply(
    bytes: &[u8],
    units: &str,
    options: &Text,
) -> Result<(Vec<u8>, Geometry)> {
    let text = options.text.trim();
    if text.is_empty() || text.len() > 16 {
        return Err(bad());
    }
    let letters: Vec<_> = text
        .bytes()
        .map(|c| glyph(c.to_ascii_uppercase()).ok_or_else(bad))
        .collect::<Result<_>>()?;
    let mask: Vec<Vec<bool>> = (0..7)
        .map(|row| {
            (0..letters.len() * 6 - 1)
                .map(|column| {
                    let bit = column % 6;
                    bit < 5 && letters[column / 6][row] & (1 << (4 - bit)) != 0
                })
                .collect()
        })
        .collect();
    apply_mask(bytes, units, &options.placement, &mask)
}

pub(in crate::auth::studio) fn apply_logo(
    bytes: &[u8],
    units: &str,
    options: &Logo,
) -> Result<(Vec<u8>, Geometry)> {
    if !options.rights_confirmed || options.quarter_turns > 3 || options.png_base64.len() > 24_000 {
        return Err(bad());
    }
    let png = STANDARD
        .decode(&options.png_base64)
        .map_err(|_| INVALID_LOGO)?;
    if image::guess_format(&png).ok() != Some(image::ImageFormat::Png) {
        return Err(INVALID_LOGO);
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(24);
    limits.max_image_height = Some(24);
    limits.max_alloc = Some(64 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| INVALID_LOGO)?.to_rgba8();
    let mut mask = (0..image.height())
        .map(|y| {
            (0..image.width())
                .map(|x| match image.get_pixel(x, y).0 {
                    [0, 0, 0, 255] => Ok(true),
                    [255, 255, 255, 255] | [_, _, _, 0] => Ok(false),
                    _ => Err(INVALID_LOGO),
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    for _ in 0..options.quarter_turns {
        mask = (0..mask[0].len())
            .map(|x| mask.iter().rev().map(|row| row[x]).collect())
            .collect();
    }
    apply_mask(bytes, units, &options.placement, &mask)
}

fn apply_mask(
    bytes: &[u8],
    units: &str,
    options: &Placement,
    mask: &[Vec<bool>],
) -> Result<(Vec<u8>, Geometry)> {
    let pitch = options.pixel_pitch_mm;
    let depth = options.depth_mm;
    if !(2. ..=15.).contains(&pitch)
        || !(0.6..=5.).contains(&depth)
        || !options.offset_x_mm.is_finite()
        || !options.offset_z_mm.is_finite()
    {
        return Err(bad());
    }
    if units != "mm" {
        return Err(UNSUPPORTED);
    }
    let (low, high, volume) = rectangular_solid(&read("model/gltf-binary", bytes)?)?;
    let raised = matches!(options.relief, Relief::Raised);
    if !raised && high[1] - low[1] - depth < 1.5 {
        return Err(UNSUPPORTED);
    }
    let columns = mask[0].len();
    let rows = mask.len();
    let start = |axis: usize, cells: usize, offset: f64| {
        let span = (cells as f64 - 0.25) * pitch;
        let start = (low[axis] + high[axis] - span) * 0.5 + offset;
        (start - low[axis] >= 1.5 && high[axis] - (start + span) >= 1.5)
            .then_some(start)
            .ok_or(UNSUPPORTED)
    };
    let x = grid(
        low[0],
        high[0],
        start(0, columns, options.offset_x_mm)?,
        columns,
        pitch,
    );
    let z = grid(
        low[2],
        high[2],
        start(2, rows, options.offset_z_mm)?,
        rows,
        pitch,
    );
    let y = if raised {
        [low[1], high[1], high[1] + depth]
    } else {
        [low[1], high[1] - depth, high[1]]
    };
    let marked = |x: usize, z: usize| x % 2 == 1 && z % 2 == 1 && mask[z / 2][x / 2];
    let pixels = mask.iter().flatten().filter(|&&marked| marked).count() as u32;
    if pixels == 0 {
        return Err(bad());
    }
    let mesh = surface(&x, &y, &z, marked, raised);
    let output = encode_glb(&mesh)?;
    let result = analyse(&read("model/gltf-binary", &output)?, "mm")?;
    let change = f64::from(pixels) * (pitch * 0.75).powi(2) * depth;
    let expected = if raised {
        volume + change
    } else {
        volume - change
    };
    if !result
        .solid_volume
        .is_some_and(|v| (v - expected).abs() <= expected * 1e-4)
    {
        return Err(UNSUPPORTED);
    }
    Ok((output, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_logo_rotates_and_forms_a_closed_relief() {
        let base = encode_glb(&surface(
            &[0., 12.],
            &[0., 4., 8.],
            &[0., 35.],
            |_, _| true,
            true,
        ))
        .unwrap();
        let mut image = image::RgbaImage::from_pixel(6, 3, image::Rgba([255, 255, 255, 255]));
        image.put_pixel(0, 0, image::Rgba([0, 0, 0, 255]));
        image.put_pixel(5, 2, image::Rgba([0, 0, 0, 255]));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut logo = Logo {
            png_base64: STANDARD.encode(png.into_inner()),
            rights_confirmed: true,
            quarter_turns: 0,
            placement: Placement {
                relief: Relief::Recessed,
                pixel_pitch_mm: 2.,
                depth_mm: 1.,
                offset_x_mm: 0.,
                offset_z_mm: 0.,
            },
        };
        assert!(apply_logo(&base, "mm", &logo).is_err());
        logo.quarter_turns = 1;
        let (bytes, shape) = apply_logo(&base, "mm", &logo).unwrap();
        assert!(shape.closed_edges);
        assert_eq!(shape.dimensions, [12., 8., 35.]);
        assert!((shape.solid_volume.unwrap() - (12. * 8. * 35. - 4.5)).abs() < 1e-6);
        assert!(binary_stl_in_mm(&bytes).is_ok());
        logo.rights_confirmed = false;
        assert!(apply_logo(&base, "mm", &logo).is_err());
        logo.rights_confirmed = true;
        logo.png_base64 = STANDARD.encode(b"<svg/>");
        assert!(apply_logo(&base, "mm", &logo).is_err());
    }

    #[test]
    fn raised_and_recessed_text_modify_the_exported_closed_solid() {
        let base = encode_glb(&surface(
            &[0., 60.],
            &[0., 4., 8.],
            &[0., 35.],
            |_, _| true,
            true,
        ))
        .unwrap();
        for (relief, height, sign) in [(Relief::Raised, 9., 1.), (Relief::Recessed, 8., -1.)] {
            let input = Text {
                text: "A1".into(),
                placement: Placement {
                    relief,
                    pixel_pitch_mm: 2.,
                    depth_mm: 1.,
                    offset_x_mm: 0.,
                    offset_z_mm: 0.,
                },
            };
            let (file, model) = apply(&base, "mm", &input).unwrap();
            assert_eq!(model.dimensions, [60., height, 35.]);
            assert!(model.closed_edges);
            let pixels: u32 = (*b"A1")
                .into_iter()
                .flat_map(|c| glyph(c).unwrap())
                .map(u8::count_ones)
                .sum();
            assert!(
                (model.solid_volume.unwrap() - (60. * 8. * 35. + sign * f64::from(pixels) * 2.25))
                    .abs()
                    < 1e-5
            );
            let stl = binary_stl_in_mm(&file).unwrap();
            assert_eq!(
                analyse(&read("model/stl", &stl).unwrap(), "mm")
                    .unwrap()
                    .dimensions,
                model.dimensions
            );
            assert!(apply(&base, "model units", &input).is_err());
            assert!(
                apply(
                    &base,
                    "mm",
                    &Text {
                        placement: Placement {
                            offset_x_mm: 25.,
                            ..input.placement
                        },
                        text: input.text,
                    }
                )
                .is_err()
            );
        }
    }
}

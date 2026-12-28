use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use manifold_rust::{cross_section::CrossSection, linalg::Vec2, types::Polygons};
use std::io::Cursor;

mod svg;

const MAX_BYTES: usize = 256 * 1024;
const MAX_POINTS: usize = 2000;
const UNSUPPORTED: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "This artwork could not be converted into printable contours. Try a simpler logo or request professional design.",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Input {
    file_base64: String,
    format: Format,
    rights_confirmed: bool,
    threshold: u8,
    invert: bool,
    size_mm: f64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Format {
    Svg,
    Png,
    Jpeg,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::auth::studio) struct Relief {
    artwork: Input,
    surface: solid::SurfacePlacement,
    depth_mm: f64,
    raised: bool,
}

pub(in crate::auth::studio) fn contours(input: &Input) -> Result<font_outline::Rings> {
    if !input.rights_confirmed
        || !(4. ..=180.).contains(&input.size_mm)
        || input.file_base64.len() > MAX_BYTES.div_ceil(3) * 4
    {
        return Err(bad());
    }
    let bytes = STANDARD
        .decode(&input.file_base64)
        .map_err(|_| UNSUPPORTED)?;
    if bytes.len() > MAX_BYTES {
        return Err(UNSUPPORTED);
    }
    let polygon = match input.format {
        Format::Svg if !input.invert => svg::parse(&bytes)?,
        Format::Svg => return Err(bad()),
        Format::Png => trace(
            bytes,
            image::ImageFormat::Png,
            input.threshold,
            input.invert,
        )?,
        Format::Jpeg => trace(
            bytes,
            image::ImageFormat::Jpeg,
            input.threshold,
            input.invert,
        )?,
    };
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for point in polygon.iter().flatten() {
        low[0] = low[0].min(point.x);
        high[0] = high[0].max(point.x);
        low[1] = low[1].min(point.y);
        high[1] = high[1].max(point.y);
    }
    let span = (high[0] - low[0]).max(high[1] - low[1]);
    if !span.is_finite() || span <= 0. {
        return Err(UNSUPPORTED);
    }
    let scale = input.size_mm / span;
    let polygon = polygon
        .into_iter()
        .map(|ring| {
            ring.into_iter()
                .map(|point| Vec2::new((point.x - low[0]) * scale, (point.y - low[1]) * scale))
                .collect()
        })
        .collect();
    let section = CrossSection::new(polygon).simplify(0.025);
    if section.is_empty() || section.num_vert() > MAX_POINTS {
        return Err(UNSUPPORTED);
    }
    Ok(section
        .to_polygons()
        .into_iter()
        .map(|ring| ring.into_iter().map(|v| [v.x, v.y]).collect())
        .collect())
}

fn trace(
    bytes: Vec<u8>,
    format: image::ImageFormat,
    threshold: u8,
    invert: bool,
) -> Result<Polygons> {
    if image::guess_format(&bytes).ok() != Some(format) {
        return Err(UNSUPPORTED);
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let mut frame = reader.decode().map_err(|_| UNSUPPORTED)?;
    if frame.width() > 96 || frame.height() > 96 {
        frame = frame.resize(96, 96, image::imageops::FilterType::Triangle);
    }
    let frame = frame.to_rgba8();
    let marked = |x, y| {
        let [r, g, b, a] = frame.get_pixel(x, y).0;
        let luma = (54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b)) / 256;
        a >= 128 && ((luma <= u32::from(threshold)) != invert)
    };
    let mut strips = Vec::new();
    for row in 0..frame.height() {
        let y = f64::from(frame.height() - row - 1);
        let mut column = 0;
        while column < frame.width() {
            if !marked(column, row) {
                column += 1;
                continue;
            }
            let left = column;
            while column < frame.width() && marked(column, row) {
                column += 1;
            }
            let [a, b] = [left, column].map(f64::from);
            strips.push(vec![
                Vec2::new(a, y),
                Vec2::new(b, y),
                Vec2::new(b, y + 1.),
                Vec2::new(a, y + 1.),
            ]);
            if strips.len() > 1000 {
                return Err(UNSUPPORTED);
            }
        }
    }
    Ok(CrossSection::new(strips).to_polygons())
}

pub(in crate::auth::studio) fn apply(
    bytes: &[u8],
    units: &str,
    edit: &Relief,
) -> Result<(Vec<u8>, Geometry)> {
    let rings = contours(&edit.artwork)?;
    solid::apply_contours(
        bytes,
        units,
        edit.surface,
        edit.raised,
        edit.depth_mm,
        rings,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(bytes: &[u8], format: Format) -> Input {
        Input {
            file_base64: STANDARD.encode(bytes),
            format,
            rights_confirmed: true,
            threshold: 128,
            invert: false,
            size_mm: 20.,
        }
    }

    fn area(rings: &font_outline::Rings) -> f64 {
        rings
            .iter()
            .map(|ring| {
                ring.iter()
                    .zip(ring.iter().cycle().skip(1))
                    .map(|([x, y], [nx, ny])| x * ny - y * nx)
                    .sum::<f64>()
                    / 2.
            })
            .sum()
    }

    #[test]
    fn svg_extracts_a_closed_hole_and_rejects_active_content() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><path fill-rule="evenodd"
             d="M0 0H20V20H0Z M5 5H15V15H5Z"/></svg>"#;
        let output = contours(&input(svg, Format::Svg)).ok().unwrap();
        assert_eq!(output.len(), 2);
        assert!((area(&output) - 300.).abs() < 1e-6);
        for fixture in [
            r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://example.com/logo.png"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect width="10" height="10"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0L10 0L10 10"/></svg>"#,
            r#"<!DOCTYPE svg [<!ENTITY label "x">]><svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#,
        ] {
            assert!(contours(&input(fixture.as_bytes(), Format::Svg)).is_err());
        }
    }

    #[test]
    fn raster_thresholds_png_and_jpeg_and_preserves_multiple_contours() {
        let mut pixels = image::RgbImage::from_pixel(32, 32, image::Rgb([255; 3]));
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            if ((3..11).contains(&x) || (20..29).contains(&x)) && (4..28).contains(&y) {
                *pixel = image::Rgb([35; 3]);
            }
        }
        for (kind, format) in [
            (image::ImageFormat::Png, Format::Png),
            (image::ImageFormat::Jpeg, Format::Jpeg),
        ] {
            let mut encoded = Cursor::new(Vec::new());
            pixels.write_to(&mut encoded, kind).unwrap();
            let mut request = input(encoded.get_ref(), format);
            let result = contours(&request).ok().unwrap();
            assert_eq!(result.len(), 2);
            assert!(area(&result) > 220.);
            request.invert = true;
            let inverted = contours(&request).ok().unwrap();
            assert_eq!(inverted.len(), 3);
            request.invert = false;
            request.threshold = 10;
            assert!(contours(&request).is_err());
        }
    }
}

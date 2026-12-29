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
    #[serde(default)]
    noise_pixels: u16,
    #[serde(default = "default_simplification")]
    simplify_mm: f64,
    #[serde(default)]
    minimum_feature_mm: f64,
    #[serde(default)]
    component: Option<u8>,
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

fn default_simplification() -> f64 {
    0.025
}

#[derive(Serialize)]
pub(in crate::auth::studio) struct Contours {
    contours: font_outline::Rings,
    component_count: usize,
}

pub(in crate::auth::studio) fn extract(input: &Input) -> Result<Contours> {
    if !input.rights_confirmed
        || !(4. ..=180.).contains(&input.size_mm)
        || input.noise_pixels > 512
        || !((0. ..=0.5).contains(&input.simplify_mm))
        || !((0. ..=3.).contains(&input.minimum_feature_mm))
        || input.component.is_some_and(|value| value == 0)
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
            input.noise_pixels,
        )?,
        Format::Jpeg => trace(
            bytes,
            image::ImageFormat::Jpeg,
            input.threshold,
            input.invert,
            input.noise_pixels,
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
    let mut section = CrossSection::new(polygon).simplify(input.simplify_mm);
    if input.minimum_feature_mm > 0. {
        let radius = input.minimum_feature_mm / 2.;
        section = section
            .offset(-radius)
            .offset(radius)
            .intersection(&section);
    }
    if section.is_empty() || section.num_vert() > MAX_POINTS {
        return Err(UNSUPPORTED);
    }
    let mut components = section.decompose();
    if components.len() > 64 {
        return Err(UNSUPPORTED);
    }
    let component_count = components.len();
    if let Some(component) = input.component {
        let position = |shape: &CrossSection| {
            shape
                .to_polygons()
                .iter()
                .flatten()
                .fold([f64::INFINITY; 2], |min, p| {
                    [min[0].min(p.x), min[1].min(p.y)]
                })
        };
        components.sort_by_cached_key(|shape| {
            let [x, y] = position(shape);
            (
                (x * 1_000_000.).round() as i64,
                (y * 1_000_000.).round() as i64,
            )
        });
        section = components
            .into_iter()
            .nth(usize::from(component - 1))
            .ok_or(UNSUPPORTED)?;
    }
    let contours = section
        .to_polygons()
        .into_iter()
        .map(|ring| ring.into_iter().map(|v| [v.x, v.y]).collect())
        .collect();
    Ok(Contours {
        contours,
        component_count,
    })
}

fn trace(
    bytes: Vec<u8>,
    format: image::ImageFormat,
    threshold: u8,
    invert: bool,
    noise_pixels: u16,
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
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let mut mask = (0..width * height)
        .map(|index| marked((index % width) as u32, (index / width) as u32))
        .collect::<Vec<_>>();
    if noise_pixels > 1 {
        remove_specks(&mut mask, width, height, usize::from(noise_pixels));
    }
    let mut strips = Vec::new();
    for (row, mask) in mask.chunks_exact(width).enumerate() {
        let y = (height - row - 1) as f64;
        let mut column = 0;
        while column < width {
            if !mask[column] {
                column += 1;
                continue;
            }
            let left = column;
            while column < width && mask[column] {
                column += 1;
            }
            let [a, b] = [left, column].map(|value| value as f64);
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

fn remove_specks(mask: &mut [bool], width: usize, height: usize, minimum: usize) {
    let mut seen = vec![false; mask.len()];
    let mut region = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        region.clear();
        region.push(start);
        seen[start] = true;
        let mut cursor = 0;
        while cursor < region.len() {
            let i = region[cursor];
            cursor += 1;
            let x = i % width;
            let y = i / width;
            for next in [
                (x > 0).then(|| i - 1),
                (x + 1 < width).then(|| i + 1),
                (y > 0).then(|| i - width),
                (y + 1 < height).then(|| i + width),
            ]
            .into_iter()
            .flatten()
            {
                if mask[next] && !seen[next] {
                    seen[next] = true;
                    region.push(next);
                }
            }
        }
        if region.len() < minimum {
            for &index in &region {
                mask[index] = false;
            }
        }
    }
}

pub(in crate::auth::studio) fn apply(
    bytes: &[u8],
    units: &str,
    edit: &Relief,
) -> Result<(Vec<u8>, Geometry)> {
    let rings = extract(&edit.artwork)?.contours;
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
            noise_pixels: 0,
            simplify_mm: default_simplification(),
            minimum_feature_mm: 0.,
            component: None,
        }
    }

    fn contours(input: &Input) -> Result<font_outline::Rings> {
        Ok(extract(input)?.contours)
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
    fn filters_raster_noise_and_selects_a_component_with_its_hole() {
        let mut image = image::RgbImage::from_pixel(40, 32, image::Rgb([255; 3]));
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let ring = (2..16).contains(&x)
                && (4..25).contains(&y)
                && !((5..13).contains(&x) && (8..20).contains(&y));
            let square = (23..35).contains(&x) && (7..23).contains(&y);
            if ring || square || (x == 39 && y == 30) {
                *pixel = image::Rgb([0; 3]);
            }
        }
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut request = input(png.get_ref(), Format::Png);
        assert_eq!(extract(&request).unwrap().component_count, 3);
        request.noise_pixels = 2;
        request.minimum_feature_mm = 0.75;
        request.simplify_mm = 0.1;
        let filtered = extract(&request).unwrap();
        assert_eq!(filtered.component_count, 2);
        request.component = Some(1);
        let selected = extract(&request).unwrap();
        assert_eq!(selected.component_count, 2);
        assert_eq!(selected.contours.len(), 2);
        assert!(area(&selected.contours) < area(&filtered.contours));
        request.component = Some(3);
        assert!(extract(&request).is_err());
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

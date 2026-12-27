use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn resource(uri: &str, mime: &str) -> Result<Vec<u8>> {
    let (header, payload) = uri.split_once(',').ok_or(INVALID)?;
    if header
        .strip_prefix("data:")
        .and_then(|value| value.strip_suffix(";base64"))
        != Some(mime)
    {
        return Err(INVALID);
    }
    STANDARD.decode(payload).map_err(|_| INVALID)
}

fn append_aligned(binary: &mut Vec<u8>, bytes: &[u8]) -> usize {
    while !binary.len().is_multiple_of(4) {
        binary.push(0);
    }
    let start = binary.len();
    binary.extend_from_slice(bytes);
    start
}

fn number(value: &Value) -> Result<usize> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(INVALID)
}

pub(in crate::auth::studio) fn pack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut document: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let buffers = document["buffers"].as_array().ok_or(INVALID)?;
    if !(1..=32).contains(&buffers.len()) {
        return Err(INVALID);
    }
    let mut binary = Vec::new();
    let mut sources = Vec::new();
    for buffer in buffers {
        let url = buffer["uri"].as_str().ok_or(INVALID)?;
        let mime = if url.starts_with("data:application/gltf-buffer;base64,") {
            "application/gltf-buffer"
        } else {
            "application/octet-stream"
        };
        let payload = resource(url, mime)?;
        if number(&buffer["byteLength"])? != payload.len() {
            return Err(INVALID);
        }
        sources.push((append_aligned(&mut binary, &payload), payload.len()));
    }
    let views = document["bufferViews"].as_array_mut().ok_or(INVALID)?;
    for view in views.iter_mut() {
        if !view.is_object() {
            return Err(INVALID);
        }
        let (start, size) = sources
            .get(number(&view["buffer"])?)
            .copied()
            .ok_or(INVALID)?;
        let offset = view.get("byteOffset").map(number).transpose()?.unwrap_or(0);
        let length = number(&view["byteLength"])?;
        if offset.checked_add(length).is_none_or(|end| end > size) {
            return Err(INVALID);
        }
        view["buffer"] = json!(0);
        view["byteOffset"] = json!(start + offset);
    }
    let mut views = std::mem::take(views);
    if let Some(images) = document.get_mut("images") {
        let images = images.as_array_mut().ok_or(INVALID)?;
        if images.len() > 64 {
            return Err(INVALID);
        }
        for image in images {
            let image = image.as_object_mut().ok_or(INVALID)?;
            if let Some(uri) = image.remove("uri") {
                let url = uri.as_str().ok_or(INVALID)?;
                let mime = if url.starts_with("data:image/jpeg;base64,") {
                    "image/jpeg"
                } else {
                    "image/png"
                };
                if image.contains_key("bufferView")
                    || image.get("mimeType").is_some_and(|value| value != mime)
                {
                    return Err(INVALID);
                }
                let bytes = resource(url, mime)?;
                super::super::files::image_check(&bytes, mime)?;
                let offset = append_aligned(&mut binary, &bytes);
                image.insert("mimeType".into(), json!(mime));
                image.insert("bufferView".into(), json!(views.len()));
                views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bytes.len()}));
            } else {
                let index = image.get("bufferView").ok_or(INVALID).and_then(number)?;
                let view = views.get(index).ok_or(INVALID)?;
                let offset = number(&view["byteOffset"])?;
                let end = offset
                    .checked_add(number(&view["byteLength"])?)
                    .ok_or(INVALID)?;
                let contents = binary.get(offset..end).ok_or(INVALID)?;
                let mime = image
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .ok_or(INVALID)?;
                super::super::files::image_check(contents, mime)?;
            }
        }
    }
    document["bufferViews"] = json!(views);
    document["buffers"] = json!([{"byteLength":binary.len()}]);
    pack_glb(&document, binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_embedded_gltf_resources_without_fetching_external_dependencies() {
        let vertices: Vec<u8> = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let indices: Vec<u8> = [0_u16, 1, 2]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let source = |bytes: &[u8]| {
            format!(
                "data:application/octet-stream;base64,{}",
                STANDARD.encode(bytes)
            )
        };
        let mut model = json!({
            "asset":{"version":"2.0"},
            "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],
            "buffers":[{"byteLength":vertices.len(),"uri":source(&vertices)},{"byteLength":indices.len(),"uri":source(&indices)}],
            "bufferViews":[{"buffer":0,"byteLength":vertices.len()},{"buffer":1,"byteLength":indices.len()}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}],
            "images":[{"uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}]
        });
        let bytes = pack(&serde_json::to_vec(&model).unwrap()).unwrap();
        let triangles = read("model/gltf-binary", &bytes).unwrap();
        assert_eq!(triangles, vec![[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]]);
        let result = gltf::Gltf::from_slice(&bytes).unwrap();
        assert!(matches!(
            result.images().next().unwrap().source(),
            gltf::image::Source::View {
                mime_type: "image/png",
                ..
            }
        ));
        model["bufferViews"][1]["byteOffset"] = json!(2);
        assert!(pack(&serde_json::to_vec(&model).unwrap()).is_err());
        model["bufferViews"][1]["byteOffset"] = json!(0);
        model["buffers"][0]["uri"] = json!("https://example.test/mesh.bin");
        assert!(pack(&serde_json::to_vec(&model).unwrap()).is_err());
    }
}

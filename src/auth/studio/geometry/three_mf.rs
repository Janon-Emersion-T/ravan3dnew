use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::io::{Cursor, Read};
use zip::ZipArchive;

const CORE: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const OPC: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const START_PART: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
const MAX_MODEL_XML: u64 = 20 * 1024 * 1024;
const MAX_INSTANCES: usize = 4096;

struct Instance {
    id: u32,
    matrix: Matrix,
}

enum Object {
    Mesh(Triangles),
    Components(Vec<Instance>),
}

fn part(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str, max_bytes: u64) -> Result<String> {
    let file = archive.by_name(name).map_err(|_| INVALID)?;
    if file.is_dir() || file.size() > max_bytes {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > max_bytes {
        return Err(INVALID);
    }
    String::from_utf8(bytes).map_err(|_| INVALID)
}

fn xml(text: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 1_500_000,
        },
    )
    .map_err(|_| INVALID)
}

fn model_path(relations: &str, standalone: bool) -> Result<String> {
    let root = xml(relations)?;
    let root = root.root_element();
    if !root.has_tag_name((OPC, "Relationships"))
        || (standalone && root.children().filter(Node::is_element).count() != 1)
    {
        return Err(INVALID);
    }
    let mut matches = root.children().filter(|node| {
        node.has_tag_name((OPC, "Relationship")) && node.attribute("Type") == Some(START_PART)
    });
    let link = matches.next().ok_or(INVALID)?;
    if matches.next().is_some() || !matches!(link.attribute("TargetMode"), None | Some("Internal"))
    {
        return Err(INVALID);
    }
    let target = link.attribute("Target").ok_or(INVALID)?;
    let relative = target.strip_prefix('/').unwrap_or(target);
    if relative.len() > 255
        || !relative.ends_with(".model")
        || relative.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    {
        return Err(INVALID);
    }
    Ok(relative.to_owned())
}

fn value<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Result<T> {
    node.attribute(name)
        .and_then(|value| value.trim().parse().ok())
        .ok_or(INVALID)
}

fn instance(node: Node<'_, '_>) -> Result<Instance> {
    let id = value(node, "objectid")?;
    if node
        .attributes()
        .any(|attribute| attribute.name() == "path")
    {
        return Err(INVALID);
    }
    let mut matrix = IDENTITY;
    if let Some(transform) = node.attribute("transform") {
        let mut numbers = transform.split_ascii_whitespace();
        for column in &mut matrix {
            for entry in &mut column[..3] {
                *entry = numbers
                    .next()
                    .and_then(|token| token.parse::<f64>().ok())
                    .filter(|n| n.is_finite())
                    .ok_or(INVALID)?;
            }
        }
        if numbers.next().is_some() {
            return Err(INVALID);
        }
    }
    Ok(Instance { id, matrix })
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>> {
    let mut items = node
        .children()
        .filter(|node| node.has_tag_name((CORE, name)));
    let first = items.next().ok_or(INVALID)?;
    if items.next().is_some() {
        return Err(INVALID);
    }
    Ok(first)
}

fn mesh(
    node: Node<'_, '_>,
    vertex_budget: &mut usize,
    face_budget: &mut usize,
) -> Result<Triangles> {
    let mut vertices: Vec<Point> = Vec::new();
    for node in child(node, "vertices")?
        .children()
        .filter(|node| node.is_element())
    {
        if !node.has_tag_name((CORE, "vertex")) || *vertex_budget == 0 {
            return Err(INVALID);
        }
        *vertex_budget -= 1;
        vertices.push([value(node, "x")?, value(node, "y")?, value(node, "z")?]);
    }
    if vertices
        .iter()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err(INVALID);
    }
    let mut triangles = Vec::new();
    for node in child(node, "triangles")?
        .children()
        .filter(|node| node.is_element())
    {
        if !node.has_tag_name((CORE, "triangle")) || *face_budget == 0 {
            return Err(INVALID);
        }
        *face_budget -= 1;
        let find = |name| {
            let index: usize = value(node, name)?;
            vertices.get(index).copied().ok_or(INVALID)
        };
        triangles.push([find("v1")?, find("v2")?, find("v3")?]);
    }
    if triangles.is_empty() {
        return Err(INVALID);
    }
    Ok(triangles)
}

fn append(
    target: &Instance,
    objects: &HashMap<u32, Object>,
    parent: Matrix,
    depth: usize,
    budget: &mut usize,
    output: &mut Triangles,
) -> Result<()> {
    if depth > 32 || *budget == 0 {
        return Err(INVALID);
    }
    *budget -= 1;
    let matrix = multiply(parent, target.matrix);
    match objects.get(&target.id).ok_or(INVALID)? {
        Object::Mesh(triangles) => {
            if output.len() + triangles.len() > MAX_TRIANGLES {
                return Err(INVALID);
            }
            let [a, b, c] =
                [matrix[0], matrix[1], matrix[2]].map(|column| [column[0], column[1], column[2]]);
            let determinant = dot(a, cross(b, c));
            if !determinant.is_finite() || determinant == 0.0 {
                return Err(INVALID);
            }
            for triangle in triangles {
                let mut transformed = triangle.map(|coordinates| {
                    std::array::from_fn(|row| {
                        matrix[3][row]
                            + (0..3)
                                .map(|col| matrix[col][row] * coordinates[col])
                                .sum::<f64>()
                    })
                });
                if determinant < 0.0 {
                    transformed.swap(1, 2);
                }
                output.push(transformed);
            }
        }
        Object::Components(components) => {
            for component in components {
                append(component, objects, matrix, depth + 1, budget, output)?;
            }
        }
    }
    Ok(())
}

pub(super) fn read(bytes: &[u8]) -> Result<Triangles> {
    read_package(bytes, false)
}

pub(super) fn read_export(bytes: &[u8]) -> Result<Triangles> {
    read_package(bytes, true)
}

fn read_package(bytes: &[u8], standalone: bool) -> Result<Triangles> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID)?;
    if archive.len() > 256 {
        return Err(INVALID);
    }
    let relationships = part(&mut archive, "_rels/.rels", 65536)?;
    let path = model_path(&relationships, standalone)?;
    if standalone {
        if archive.len() != 3
            || !archive
                .file_names()
                .all(|name| ["_rels/.rels", "[Content_Types].xml", path.as_str()].contains(&name))
        {
            return Err(INVALID);
        }
        let content_types = part(&mut archive, "[Content_Types].xml", 65_536)?;
        if !xml(&content_types)?.root_element().has_tag_name((
            "http://schemas.openxmlformats.org/package/2006/content-types",
            "Types",
        )) {
            return Err(INVALID);
        }
    }
    let payload = part(&mut archive, &path, MAX_MODEL_XML)?;
    let document = xml(&payload)?;
    let root = document.root_element();
    if !root.has_tag_name((CORE, "model"))
        || root
            .attribute("requiredextensions")
            .is_some_and(|value| !value.trim().is_empty())
    {
        return Err(INVALID);
    }
    let units_mm = match root.attribute("unit").unwrap_or("millimeter") {
        "micron" => 0.001,
        "millimeter" => 1.,
        "centimeter" => 10.,
        "meter" => 1000.,
        "inch" => 25.4,
        "foot" => 304.8,
        _ => return Err(INVALID),
    };
    let mut objects = HashMap::new();
    let mut vertices = MAX_TRIANGLES * 3;
    let mut faces = MAX_TRIANGLES;
    let mut definitions = MAX_INSTANCES;
    for object in child(root, "resources")?
        .children()
        .filter(|node| node.has_tag_name((CORE, "object")))
    {
        let id: u32 = value(object, "id")?;
        if id == 0 || definitions == 0 {
            return Err(INVALID);
        }
        definitions -= 1;
        let mut content = object.children().filter(|node| {
            node.has_tag_name((CORE, "mesh")) || node.has_tag_name((CORE, "components"))
        });
        let shape = content.next().ok_or(INVALID)?;
        if content.next().is_some() {
            return Err(INVALID);
        }
        let object = if shape.has_tag_name((CORE, "mesh")) {
            Object::Mesh(mesh(shape, &mut vertices, &mut faces)?)
        } else {
            let mut components = Vec::new();
            for node in shape.children().filter(|node| node.is_element()) {
                if !node.has_tag_name((CORE, "component")) || definitions == 0 {
                    return Err(INVALID);
                }
                definitions -= 1;
                let reference = instance(node)?;
                if !objects.contains_key(&reference.id) {
                    return Err(INVALID);
                }
                components.push(reference);
            }
            if components.is_empty() {
                return Err(INVALID);
            }
            Object::Components(components)
        };
        if objects.insert(id, object).is_some() {
            return Err(INVALID);
        }
    }
    let mut output = Vec::new();
    let mut budget = MAX_INSTANCES;
    let mut scale = IDENTITY;
    for (axis, column) in scale.iter_mut().enumerate().take(3) {
        column[axis] = units_mm;
    }
    for item in child(root, "build")?
        .children()
        .filter(|node| node.has_tag_name((CORE, "item")))
    {
        match item.attribute("printable") {
            Some("false" | "0") => continue,
            Some("true" | "1") | None => {}
            _ => return Err(INVALID),
        }
        append(
            &instance(item)?,
            &objects,
            scale,
            0,
            &mut budget,
            &mut output,
        )?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package(target: &str, model: &str) -> Vec<u8> {
        let relations = format!(
            r#"<Relationships xmlns="{OPC}">
            <Relationship Target="{target}" Id="fixture" Type="{START_PART}"/>
            </Relationships>"#
        );
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in [
            (
                "[Content_Types].xml",
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
                <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
                <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            </Types>"#,
            ),
            ("_rels/.rels", relations.as_str()),
            ("3D/input.model", model),
        ] {
            archive.start_file(name, options).unwrap();
            archive.write_all(content.as_bytes()).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn assembled_3mf_converts_units_transforms_and_mirror_orientation() {
        let model = format!(
            r#"<model xmlns="{CORE}" unit="inch"><resources>
        <object id="1" type="model"><mesh><vertices>
          <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/>
          <vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/>
        </vertices><triangles>
          <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/>
          <triangle v1="1" v2="2" v3="3"/><triangle v1="2" v2="0" v3="3"/>
        </triangles></mesh></object>
        <object id="2"><components><component objectid="1" transform="-1 0 0 0 1 0 0 0 1 2 0 0"/></components></object>
        </resources><build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 4 0 0"/>
        <item objectid="1" printable="false"/></build></model>"#
        );
        let source = package("/3D/input.model", &model);
        let triangles = super::super::read("model/3mf", &source).unwrap();
        assert_eq!(read_export(&source).unwrap(), triangles);
        assert_eq!(triangles.len(), 4);
        assert!((triangles[0][0][0] - 152.4).abs() < 1e-9);
        let result = analyse(&triangles, "mm").unwrap();
        assert!(result.closed_edges);
        assert!(
            result
                .dimensions
                .iter()
                .all(|&axis| (axis - 25.4).abs() < 1e-9)
        );
        assert!((result.solid_volume.unwrap() - 25.4_f64.powi(3) / 6.).abs() < 1e-8);

        assert!(read(&package("/3D/../input.model", &model)).is_err());
        assert!(read(&package("https://example.test/input.model", &model)).is_err());
        assert!(
            read(&package(
                "/3D/input.model",
                &model.replace("unit=\"inch\"", "requiredextensions=\"p\"")
            ))
            .is_err()
        );
        assert!(
            read(&package(
                "/3D/input.model",
                &model.replace("objectid=\"1\" transform", "objectid=\"2\" transform")
            ))
            .is_err()
        );
        assert!(
            read(&package(
                "/3D/input.model",
                &format!("<!DOCTYPE model [<!ENTITY test 'test'>]>{model}")
            ))
            .is_err()
        );
    }
}

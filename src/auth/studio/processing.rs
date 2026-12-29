use super::*;
use axum::extract::Path;
use serde::Serialize;

pub(super) mod parts;

pub(super) const OPERATIONS: &[&str] = &[
    "retopology",
    "texturing",
    "format_conversion",
    "smart_uv",
    "print_repair",
    "mesh_segmentation",
    "mesh_completion",
];

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum PrintFormat {
    Stl,
    #[serde(rename = "3mf")]
    ThreeMf,
}

impl PrintFormat {
    fn wire(self) -> &'static str {
        match self {
            Self::Stl => "STL",
            Self::ThreeMf => "3MF",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Stl => "model/stl",
            Self::ThreeMf => "model/3mf",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub(super) enum Operation {
    PrintCheck {
        longest_side_mm: u32,
    },
    PrintRepair {
        longest_side_mm: u32,
    },
    SmartUv {
        bake: bool,
    },
    MeshSegmentation {
        granularity: parts::Granularity,
        split_by_connectivity: bool,
    },
    MeshCompletion {
        mode: parts::Mode,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        part_names: Vec<String>,
    },
    Retopology {
        face_limit: i32,
    },
    Texturing {
        texture_prompt: String,
    },
    FormatConversion {
        format: PrintFormat,
        longest_side_mm: u32,
    },
}

impl Operation {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Retopology { .. } => "retopology",
            Self::Texturing { .. } => "texturing",
            Self::FormatConversion { .. } => "format_conversion",
            Self::SmartUv { .. } => "smart_uv",
            Self::PrintCheck { .. } => "print_check",
            Self::PrintRepair { .. } => "print_repair",
            Self::MeshSegmentation { .. } => "mesh_segmentation",
            Self::MeshCompletion { .. } => "mesh_completion",
        }
    }

    fn validate(&mut self) -> Result<()> {
        match self {
            Self::PrintCheck { longest_side_mm } | Self::PrintRepair { longest_side_mm }
                if !(1..=10_000).contains(longest_side_mm) =>
            {
                Err(bad())
            }
            Self::PrintCheck { .. } | Self::PrintRepair { .. } => Ok(()),
            Self::Retopology { face_limit } if !(500..=20_000).contains(face_limit) => Err(bad()),
            Self::FormatConversion {
                longest_side_mm, ..
            } if !(1..=10_000).contains(longest_side_mm) => Err(bad()),
            Self::Retopology { .. }
            | Self::FormatConversion { .. }
            | Self::SmartUv { .. }
            | Self::MeshSegmentation { .. } => Ok(()),
            Self::MeshCompletion { part_names, .. } => {
                if part_names.len() > 16 || part_names.iter().any(|name| !parts::valid_name(name)) {
                    return Err(bad());
                }
                part_names.sort();
                if part_names.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(bad());
                }
                Ok(())
            }
            Self::Texturing { texture_prompt } => {
                *texture_prompt = clean(texture_prompt, 500, false)?.to_owned();
                Ok(())
            }
        }
    }

    pub(super) fn output(
        &self,
        bytes: Vec<u8>,
    ) -> Result<(Vec<u8>, geometry::Geometry, Option<files::File>)> {
        if let Self::FormatConversion {
            format,
            longest_side_mm,
        } = self
        {
            let mime = format.mime();
            let mesh = match format {
                PrintFormat::Stl => geometry::read(mime, &bytes)?,
                PrintFormat::ThreeMf => geometry::read_3mf_export(&bytes)?,
            };
            let geometry = geometry::analyse(&mesh, "mm")?;
            let longest = geometry.dimensions.into_iter().fold(0_f64, f64::max);
            let target = f64::from(*longest_side_mm);
            if (longest - target).abs() > (target * 0.001).max(0.05) {
                return Err(Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The converted model does not match the requested size",
                ));
            }
            let preview = geometry::encode_glb(&mesh)?;
            let artifact = files::File {
                name: format!("converted.{}", format.wire().to_ascii_lowercase()),
                mime: mime.into(),
                contents: bytes,
            };
            Ok((preview, geometry, Some(artifact)))
        } else if matches!(self, Self::SmartUv { .. }) {
            let mesh = geometry::read_uv_glb(&bytes)?;
            Ok((bytes, geometry::analyse(&mesh, "model units")?, None))
        } else {
            if matches!(self, Self::MeshSegmentation { .. }) {
                parts::validate_segmented_glb(&bytes)?;
            }
            glb_output(bytes)
        }
    }

    pub(super) fn payload(&self, token: &str) -> (&'static str, Value) {
        match self {
            Self::PrintCheck { longest_side_mm } | Self::PrintRepair { longest_side_mm } => (
                "/mesh/print-autofix",
                json!({"input":token,"model":"default",
                       "autofix_3d_printer":matches!(self, Self::PrintRepair { .. }),
                       "max_size_3d_printer":longest_side_mm}),
            ),
            Self::SmartUv { bake } => (
                "/mesh/uv",
                json!({"input":token,"model":"default","bake":bake}),
            ),
            Self::MeshSegmentation {
                granularity,
                split_by_connectivity,
            } => (
                "/mesh/segment",
                json!({"input":token,"model":parts::SEGMENTATION_MODEL,"segmentation_mode":"part",
                    "segmentation_granularity":granularity,"split_by_connectivity":split_by_connectivity}),
            ),
            Self::MeshCompletion { mode, part_names } => {
                let mut body =
                    json!({"input":token,"model":parts::COMPLETION_MODEL,"completion_mode":mode});
                if !part_names.is_empty() {
                    body["part_names"] = json!(part_names);
                }
                ("/mesh/complete", body)
            }
            Self::Retopology { face_limit } => (
                "/mesh/decimate",
                json!({
                    "input":token,"model":"v3.0","face_limit":face_limit,"quad":false,"smart_uv":true,
                }),
            ),
            Self::FormatConversion {
                format,
                longest_side_mm,
            } => (
                "/models/convert",
                json!({"input":token,"format":format.wire(),"scale_mode":"longest_side",
                       "scale_value":f64::from(*longest_side_mm)/1000.0}),
            ),
            Self::Texturing { texture_prompt } => (
                "/models/texture",
                json!({
                    "input":token,"model":"v3.5-20260815","texture_quality":"standard","pbr":true,
                    "texture_prompt":{"text":texture_prompt},
                }),
            ),
        }
    }
}

pub(super) fn glb_output(
    bytes: Vec<u8>,
) -> Result<(Vec<u8>, geometry::Geometry, Option<files::File>)> {
    let mesh = geometry::read("model/gltf-binary", &bytes)?;
    Ok((bytes, geometry::analyse(&mesh, "model units")?, None))
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Model {
    pub(super) version: Uuid,
    #[serde(flatten)]
    pub(super) operation: Operation,
}

#[derive(Deserialize)]
pub(super) struct Request {
    pub(super) id: Uuid,
    pub(super) revision: i64,
    pub(super) authorized_units: i32,
    pub(super) promo_code: Option<String>,
    pub(super) promotion_version: Option<String>,
    consent: bool,
    #[serde(flatten)]
    pub(super) model: Model,
}

const APPROVED_SOURCE: &str = "SELECT CASE WHEN $3 THEN f.contents ELSE ''::bytea END,
    (v.geometry->>'triangles')::bigint
    FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
    JOIN studio_projects p ON p.id=v.project_id
    WHERE v.project_id=$1 AND v.id=$2 AND p.state='draft' AND f.mime='model/gltf-binary'
      AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'";

pub(super) async fn approved_version(
    tx: &mut Tx<'_>,
    project: Uuid,
    version: Uuid,
) -> Result<Option<i64>> {
    let (_, triangles): (Vec<u8>, Option<i64>) = sqlx::query_as(APPROVED_SOURCE)
        .bind(project)
        .bind(version)
        .bind(false)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(MISSING)?;
    Ok(triangles)
}

pub(super) async fn approved(tx: &mut Tx<'_>, project: Uuid, model: &Model) -> Result<()> {
    let triangles = approved_version(tx, project, model.version).await?;
    if matches!(model.operation, Operation::SmartUv { .. })
        && !triangles.is_some_and(|count| (1..=80_000).contains(&count))
    {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Smart UV requires an approved mesh with at most 80,000 triangles",
        ));
    }
    if matches!(model.operation, Operation::MeshSegmentation { .. })
        && !triangles.is_some_and(|count| (1..=160_000).contains(&count))
    {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Segmentation needs an approved triangle mesh",
        ));
    }
    if let Operation::MeshCompletion { part_names, .. } = &model.operation {
        parts::completion_source(&mut **tx, project, model.version, None).await?;
        if !part_names.is_empty() {
            let names = parts::available_names(&mut **tx, project, model.version).await?;
            if part_names
                .iter()
                .any(|name| names.binary_search(name).is_err())
            {
                return Err(Error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Choose parts from the approved segmentation.",
                ));
            }
        }
    }
    Ok(())
}

pub(super) async fn source(db: &PgPool, project: Uuid, version: Uuid) -> Result<Vec<u8>> {
    let (bytes, _): (Vec<u8>, Option<i64>) = sqlx::query_as(APPROVED_SOURCE)
        .bind(project)
        .bind(version)
        .bind(true)
        .fetch_optional(db)
        .await?
        .ok_or(MISSING)?;
    Ok(bytes)
}
async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(mut request): Json<Request>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !request.consent || !(0..=100).contains(&request.authorized_units) {
        return Err(bad());
    }
    request.model.operation.validate()?;
    let id = jobs::enqueue_processing(&db, user, project, request).await?;
    Ok(private(json!({"id":id})))
}

async fn download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let customer = owner(&db, &h).await?;
    let file: files::File = sqlx::query_as(
        "SELECT f.name,f.mime,f.contents
         FROM studio_conversion_outputs o JOIN studio_projects p ON p.id=o.project_id
         JOIN studio_files f ON f.project_id=o.project_id AND f.id=o.file_id
         WHERE o.project_id=$1 AND o.version_id=$2 AND p.user_id=$3 AND p.state<>'deleted'
           AND (SELECT decision FROM studio_reviews WHERE version_id=o.version_id ORDER BY id DESC LIMIT 1)='approved'",
    ).bind(project).bind(version).bind(customer).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok((
        [
            ("content-type", file.mime.as_str()),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
            (
                "content-disposition",
                if file.mime == "model/stl" {
                    "attachment; filename=converted.stl"
                } else {
                    "attachment; filename=converted.3mf"
                },
            ),
        ],
        file.contents,
    )
        .into_response())
}

async fn completion_parts(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    projects::owned(&db, project, user).await?;
    parts::completion_source(&db, project, version, None).await?;
    let names = parts::available_names(&db, project, version).await?;
    Ok(private(json!({"parts":names})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/projects/{project}/processing", post(submit))
        .route(
            "/api/studio/projects/{project}/versions/{version}/completion-parts",
            get(completion_parts),
        )
        .route(
            "/api/studio/projects/{project}/versions/{version}/conversion",
            get(download),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_completion_preserves_all_parts_and_validates_selected_names() {
        let mut all = Operation::MeshCompletion {
            mode: parts::Mode::QuickCap,
            part_names: vec![],
        };
        all.validate().unwrap();
        let (path, payload) = all.payload("source_task");
        assert_eq!(path, "/mesh/complete");
        assert!(payload.get("part_names").is_none());
        let mut selected = Operation::MeshCompletion {
            mode: parts::Mode::AiCompletion,
            part_names: vec!["tripo_part_5".into(), "tripo_part_3".into()],
        };
        selected.validate().unwrap();
        assert_eq!(
            selected.payload("source_task").1["part_names"],
            json!(["tripo_part_3", "tripo_part_5"])
        );
        let mut invalid = Operation::MeshCompletion {
            mode: parts::Mode::QuickCap,
            part_names: vec!["anything".into()],
        };
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn smart_uv_submits_a_private_token_and_bake_preference() {
        for bake in [true, false] {
            let operation = Operation::SmartUv { bake };
            let (route, body) = operation.payload("file_ApprovedModel");
            assert_eq!(route, "/mesh/uv");
            assert_eq!(
                body,
                json!({"input":"file_ApprovedModel","model":"default","bake":bake})
            );
        }
    }

    #[test]
    fn conversion_checks_the_requested_size_and_format() {
        let stl = b"solid part\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 100 0 0\nvertex 0 50 0\nendloop\nendfacet\nendsolid part\n";
        let conversion = Operation::FormatConversion {
            format: PrintFormat::Stl,
            longest_side_mm: 100,
        };
        let (preview, geometry, artifact) = conversion.output(stl.to_vec()).unwrap();
        assert!(preview.starts_with(b"glTF"));
        assert_eq!(geometry.dimensions, [100., 50., 0.]);
        assert_eq!(artifact.unwrap().contents.as_slice(), stl);
        assert!(
            Operation::FormatConversion {
                format: PrintFormat::Stl,
                longest_side_mm: 101
            }
            .output(stl.to_vec())
            .is_err()
        );
        assert!(
            Operation::FormatConversion {
                format: PrintFormat::ThreeMf,
                longest_side_mm: 100
            }
            .output(stl.to_vec())
            .is_err()
        );
        assert!(
            Operation::FormatConversion {
                format: PrintFormat::Stl,
                longest_side_mm: 0
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn texturing_uses_the_documented_tripo_prompt_object() {
        let mut texture = Operation::Texturing {
            texture_prompt: "  Matte blue  ".into(),
        };
        texture.validate().unwrap();
        let (path, payload) = texture.payload("file_Model");
        assert_eq!(path, "/models/texture");
        assert_eq!(payload["input"], "file_Model");
        assert_eq!(payload["model"], "v3.5-20260815");
        assert_eq!(payload["texture_prompt"]["text"], "Matte blue");
        assert_eq!(payload["texture_quality"], "standard");
        assert!(
            Operation::Retopology { face_limit: 20_001 }
                .validate()
                .is_err()
        );
    }
}

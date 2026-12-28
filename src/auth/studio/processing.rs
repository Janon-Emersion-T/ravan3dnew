use super::*;
use axum::extract::Path;
use serde::Serialize;

pub(super) const OPERATIONS: &[&str] = &["retopology", "texturing"];

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub(super) enum Operation {
    Retopology { face_limit: i32 },
    Texturing { texture_prompt: String },
}

impl Operation {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Retopology { .. } => "retopology",
            Self::Texturing { .. } => "texturing",
        }
    }

    fn validate(&mut self) -> Result<()> {
        match self {
            Self::Retopology { face_limit } if !(500..=20_000).contains(face_limit) => Err(bad()),
            Self::Retopology { .. } => Ok(()),
            Self::Texturing { texture_prompt } => {
                *texture_prompt = clean(texture_prompt, 500, false)?.to_owned();
                Ok(())
            }
        }
    }

    pub(super) fn payload(&self, token: &str) -> (&'static str, Value) {
        match self {
            Self::Retopology { face_limit } => (
                "/mesh/decimate",
                json!({
                    "input":token,"model":"v3.0","face_limit":face_limit,"quad":false,"smart_uv":true,
                }),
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

const APPROVED_SOURCE: &str = "SELECT CASE WHEN $3 THEN f.contents ELSE ''::bytea END
    FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
    JOIN studio_projects p ON p.id=v.project_id
    WHERE v.project_id=$1 AND v.id=$2 AND p.state='draft' AND f.mime='model/gltf-binary'
      AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'";

pub(super) async fn approved(tx: &mut Tx<'_>, project: Uuid, version: Uuid) -> Result<()> {
    sqlx::query_scalar::<_, Vec<u8>>(APPROVED_SOURCE)
        .bind(project)
        .bind(version)
        .bind(false)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(MISSING)?;
    Ok(())
}

pub(super) async fn source(db: &PgPool, project: Uuid, version: Uuid) -> Result<Vec<u8>> {
    sqlx::query_scalar(APPROVED_SOURCE)
        .bind(project)
        .bind(version)
        .bind(true)
        .fetch_optional(db)
        .await?
        .ok_or(MISSING)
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

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route("/api/studio/projects/{project}/processing", post(submit))
}

#[cfg(test)]
mod tests {
    use super::*;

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

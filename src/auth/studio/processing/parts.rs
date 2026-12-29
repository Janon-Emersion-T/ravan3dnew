use super::*;

pub(in crate::auth::studio) const SEGMENTATION_MODEL: &str = "v2.0-20260430";
pub(in crate::auth::studio) const COMPLETION_MODEL: &str = "v1.0-20250506";

const INVALID_RESULT: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "The segmented model does not contain supported named mesh parts",
);
const COMPLETION_SOURCE_UNAVAILABLE: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Mesh completion needs a reviewed segmentation result from the last seven days using the same provider credential",
);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::auth::studio) enum Granularity {
    Simple,
    Balanced,
    Detailed,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::auth::studio) enum Mode {
    AiCompletion,
    QuickCap,
}

pub(in crate::auth::studio) async fn completion_source<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    project: Uuid,
    version: Uuid,
    credential: Option<i64>,
) -> Result<Uuid> {
    sqlx::query_scalar(
        "SELECT j.provider_task FROM studio_versions v
         JOIN studio_jobs j ON j.id=v.job_id AND j.project_id=v.project_id
         JOIN studio_usage u ON u.id=j.usage_id AND u.provider='tripo'
         JOIN studio_providers p ON p.name='tripo'
         WHERE v.project_id=$1 AND v.id=$2
           AND j.operation='mesh_segmentation' AND j.status='approved'
           AND j.provider_task IS NOT NULL AND j.created_at>now()-interval '7 days'
           AND u.credential_version=coalesce($3,p.credential_version)
           AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'",
    ).bind(project).bind(version).bind(credential).fetch_optional(executor).await?
        .ok_or(COMPLETION_SOURCE_UNAVAILABLE)
}

pub(super) fn valid_name(name: &str) -> bool {
    name.strip_prefix("tripo_part_").is_some_and(|id| {
        !id.is_empty() && id.len() <= 10 && id.bytes().all(|c| c.is_ascii_digit())
    })
}

pub(super) async fn available_names<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    project: Uuid,
    version: Uuid,
) -> Result<Vec<String>> {
    let bytes:Vec<u8>=sqlx::query_scalar(
        "SELECT f.contents FROM studio_versions v JOIN studio_files f ON f.project_id=v.project_id AND f.id=v.file_id
         WHERE v.project_id=$1 AND v.id=$2 AND f.mime='model/gltf-binary'",
    ).bind(project).bind(version).fetch_optional(executor).await?.ok_or(INVALID_RESULT)?;
    names_in_glb(&bytes)
}

pub(super) fn validate_segmented_glb(bytes: &[u8]) -> Result<()> {
    names_in_glb(bytes).map(|_| ())
}

fn names_in_glb(bytes: &[u8]) -> Result<Vec<String>> {
    let glb = gltf::Glb::from_slice(bytes).map_err(|_| INVALID_RESULT)?;
    let document: Value = serde_json::from_slice(&glb.json).map_err(|_| INVALID_RESULT)?;
    let nodes = document["nodes"].as_array().ok_or(INVALID_RESULT)?;
    let scene = document["scene"].as_u64().unwrap_or(0) as usize;
    let roots = document["scenes"][scene]["nodes"]
        .as_array()
        .ok_or(INVALID_RESULT)?;
    let mut pending = roots.iter().collect::<Vec<_>>();
    let mut names = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(index) = pending.pop() {
        let index = index.as_u64().ok_or(INVALID_RESULT)? as usize;
        if !seen.insert(index) {
            continue;
        }
        let node = nodes.get(index).ok_or(INVALID_RESULT)?;
        if node["mesh"].as_u64().is_some()
            && let Some(name) = node["name"].as_str()
            && valid_name(name)
            && !names.insert(name.to_owned())
        {
            return Err(INVALID_RESULT);
        }
        if let Some(children) = node["children"].as_array() {
            pending.extend(children);
        }
    }
    if !(1..=1000).contains(&names.len()) {
        return Err(INVALID_RESULT);
    }
    let mut names = names.into_iter().collect::<Vec<_>>();
    names.sort();
    Ok(names)
}

use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path},
    routing::put,
};
use serde_json::Value;

const MAX_BYTES: usize = 12 * 1024 * 1024;

fn embeds_resources(document: &Value) -> bool {
    match document {
        Value::Array(items) => items.iter().all(embeds_resources),
        Value::Object(fields) => {
            !fields.contains_key("uri") && fields.values().all(embeds_resources)
        }
        _ => true,
    }
}

pub(super) fn validate_glb(bytes: &[u8]) -> Result<()> {
    let invalid = || {
        Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Upload a self-contained glTF 2.0 GLB",
        )
    };
    if !(20..=MAX_BYTES).contains(&bytes.len()) || &bytes[..4] != b"glTF" {
        return Err(invalid());
    }
    let word = |start| u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap());
    let end = (word(12) as usize).checked_add(20).ok_or_else(invalid)?;
    if word(4) != 2
        || word(8) as usize != bytes.len()
        || word(16) != 0x4e4f534a
        || !(24..=bytes.len()).contains(&end)
        || !end.is_multiple_of(4)
    {
        return Err(invalid());
    }
    let document: Value = serde_json::from_slice(&bytes[20..end]).map_err(|_| invalid())?;
    if document.pointer("/asset/version").and_then(Value::as_str) != Some("2.0")
        || !document
            .get("meshes")
            .and_then(Value::as_array)
            .is_some_and(|meshes| !meshes.is_empty())
        || !embeds_resources(&document)
        || document
            .get("extensionsUsed")
            .and_then(Value::as_array)
            .is_some_and(|extensions| {
                extensions.iter().any(|extension| {
                    matches!(
                        extension.as_str(),
                        Some(
                            "KHR_draco_mesh_compression"
                                | "EXT_meshopt_compression"
                                | "KHR_texture_basisu"
                                | "EXT_texture_webp"
                                | "EXT_texture_avif"
                        )
                    )
                })
            })
    {
        return Err(invalid());
    }
    if end < bytes.len()
        && (bytes.len() - end < 8
            || word(end + 4) != 0x004e4942
            || word(end) as usize != bytes.len() - end - 8)
    {
        return Err(invalid());
    }
    Ok(())
}

async fn fetch_model(State(db): State<PgPool>, Path(product): Path<Uuid>) -> Result<Response> {
    let blob: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT m.contents FROM catalog_preview_models m JOIN catalog_products p ON p.id = m.product_id
         JOIN catalog_categories c ON c.id = p.category_id WHERE p.id = $1 AND p.published AND c.active",
    )
    .bind(product)
    .fetch_optional(&db)
    .await?;
    let blob = blob.ok_or(Error(StatusCode::NOT_FOUND, "Preview unavailable"))?;
    Ok((
        [
            ("content-type", "model/gltf-binary"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        blob,
    )
        .into_response())
}

async fn exists(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<Json<Value>> {
    staff::permission(&db, &h, "catalog.manage").await?;
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM catalog_preview_models WHERE product_id = $1)",
    )
    .bind(product)
    .fetch_one(&db)
    .await?;
    Ok(Json(json!({"present": present})))
}

async fn upload(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    content: Bytes,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    validate_glb(&content)?;
    let mut tx = db.begin().await?;
    let result = sqlx::query(
        "INSERT INTO catalog_preview_models(product_id, contents)
         SELECT id,$2 FROM catalog_products WHERE id = $1
         ON CONFLICT(product_id) DO UPDATE SET contents = EXCLUDED.contents, uploaded_at = now()",
    )
    .bind(product)
    .bind(content.as_ref())
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() != 1 {
        return Err(Error(StatusCode::NOT_FOUND, "Product unavailable"));
    }
    audit(&mut tx, actor, product, "catalog.preview.upload").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM catalog_preview_models WHERE product_id = $1")
        .bind(product)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, actor, product, "catalog.preview.remove").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: Uuid,
    product: Uuid,
    event: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES ($1,$2,jsonb_build_object('product',$3::uuid))")
        .bind(actor)
        .bind(event)
        .bind(product)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/catalog/previews/{product}", get(fetch_model))
        .route(
            "/api/admin/catalog/previews/{product}",
            get(exists).delete(remove),
        )
        .route(
            "/api/admin/catalog/previews/{product}",
            put(upload).layer(DefaultBodyLimit::max(MAX_BYTES)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glb(json: &str) -> Vec<u8> {
        let mut body = json.as_bytes().to_vec();
        while !body.len().is_multiple_of(4) {
            body.push(b' ');
        }
        let mut bytes = b"glTF".to_vec();
        for word in [2, 20 + body.len() as u32, body.len() as u32, 0x4e4f534a] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(body);
        bytes
    }

    #[test]
    fn preview_requires_glb_without_external_resources() {
        let plain = r#"{"asset":{"version":"2.0"},"meshes":[{"primitives":[]}]}"#;
        assert!(validate_glb(&glb(plain)).is_ok());
        let external = r#"{"asset":{"version":"2.0"},"meshes":[{}],"buffers":[{"uri":"https://example.test/model.bin"}]}"#;
        assert!(validate_glb(&glb(external)).is_err());
        let mut truncated = glb(plain);
        truncated.pop();
        let mut oversized_chunk = glb(plain);
        oversized_chunk[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(validate_glb(&oversized_chunk).is_err());
        assert!(validate_glb(&truncated).is_err());
    }
}

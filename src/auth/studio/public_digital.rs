use super::*;
use axum::extract::{Path, Query};

#[derive(Deserialize)]
struct Filters {
    #[serde(default)]
    q: String,
    license: Option<String>,
    #[serde(default)]
    page: u32,
}

async fn browse(State(db): State<PgPool>, Query(filters): Query<Filters>) -> Result<Response> {
    if filters.page > 10000
        || filters.q.len() > 120
        || filters
            .license
            .as_deref()
            .is_some_and(|v| !matches!(v, "personal" | "commercial"))
    {
        return Err(bad());
    }
    let mut rows:Value=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY lower(title),id),'[]') FROM (
        SELECT id,title,description,price_cents,license,license_terms,max_downloads,entitlement_days,membership_discount
        FROM studio_public_digital_catalog WHERE ($1::text IS NULL OR license=$1)
            AND strpos(lower(title||' '||description),lower($2))>0
        ORDER BY lower(title),id LIMIT 25 OFFSET $3) t")
        .bind(filters.license).bind(filters.q.trim()).bind(i64::from(filters.page)*24).fetch_one(&db).await?;
    let items = rows.as_array_mut().ok_or_else(bad)?;
    let more = items.len() > 24;
    items.truncate(24);
    Ok(private(json!({"items":rows,"more":more,"currency":"CAD"})))
}

#[derive(Deserialize)]
struct Publication {
    title: String,
    description: String,
    published: bool,
    revision: i64,
    rights_confirmed: bool,
}

async fn publish(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(version): Path<Uuid>,
    Json(input): Json<Publication>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.digital.publish").await?;
    let title = clean(&input.title, 140, false)?;
    let description = clean(&input.description, 2000, true)?;
    if input.published && !input.rights_confirmed {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let eligible:Option<bool>=sqlx::query_scalar("SELECT d.enabled AND d.artifact_id IS NOT NULL AND btrim(d.license_terms)<>''
        AND p.state<>'deleted' AND NOT EXISTS (SELECT 1 FROM studio_completed_design_versions WHERE version_id=v.id) AND coalesce((SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved',false)
        FROM studio_digital_policies d JOIN studio_versions v ON v.id=d.version_id
        JOIN studio_projects p ON p.id=v.project_id WHERE d.version_id=$1 FOR UPDATE OF p,d")
        .bind(version).fetch_optional(&mut *tx).await?;
    if eligible.is_none() || (input.published && eligible != Some(true)) {
        return Err(CHANGED);
    }
    let revision: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM studio_public_listings WHERE version_id=$1")
            .bind(version)
            .fetch_optional(&mut *tx)
            .await?;
    if input.revision != revision.unwrap_or_default() {
        return Err(CHANGED);
    }
    let id:Uuid=sqlx::query_scalar("INSERT INTO studio_public_listings(id,version_id,title,description,published,actor)
        VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(version_id) DO UPDATE SET title=excluded.title,description=excluded.description,
        published=excluded.published,actor=excluded.actor,updated_at=now(),revision=studio_public_listings.revision+1 RETURNING id")
        .bind(Uuid::new_v4()).bind(version).bind(title).bind(description).bind(input.published).bind(actor).fetch_one(&mut *tx).await?;
    audit(&mut tx,actor,"studio.digital.publication",json!({"id":id,"version":version,"rights_confirmed":input.rights_confirmed,"published":input.published,"title":title})).await?;
    tx.commit().await?;
    Ok(private(json!({"id":id,"revision":input.revision+1})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/catalog/digital", get(browse))
        .route("/api/admin/studio/versions/{id}/publication", post(publish))
}

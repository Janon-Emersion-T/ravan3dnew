use super::*;
use axum::extract::Path;
use serde::Serialize;
use std::collections::HashSet;

const UNAVAILABLE_OPTIONS: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "The selected manufacturing options are unavailable for this model.",
);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Swatch {
    id: Uuid,
    label: String,
    hex: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    id: Uuid,
    revision: i64,
    material: String,
    technology: String,
    specification: String,
    material_premium_cents: i32,
    max_colors: i32,
    enabled: bool,
    colors: Vec<Color>,
    finishes: Vec<Finish>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Color {
    id: Uuid,
    premium_cents: i32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    label: String,
    premium_cents: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    revision: i64,
    version: Uuid,
    profile: Uuid,
    colors: Vec<Uuid>,
    finish: String,
}

const CATALOG: &str = "SELECT coalesce(jsonb_agg(p ORDER BY p.material,p.technology,p.id),'[]')::text
    FROM (SELECT m.id,m.material,m.technology,m.specification,m.material_premium_cents,
           m.max_colors,m.enabled,m.revision,
           coalesce((SELECT jsonb_agg(jsonb_build_object('id',s.id,'label',s.label,'hex',s.hex,
                 'premium_cents',c.premium_cents) ORDER BY s.label,s.id)
              FROM studio_profile_colors c JOIN studio_color_swatches s ON s.id=c.swatch_id
              WHERE c.profile_id=m.id AND ($1 OR s.enabled)),'[]') AS colors,
           coalesce((SELECT jsonb_agg(jsonb_build_object('label',f.label,'premium_cents',f.premium_cents)
                 ORDER BY f.label) FROM studio_profile_finishes f WHERE f.profile_id=m.id),'[]') AS finishes
    FROM studio_production_profiles m JOIN studio_materials base ON base.name=m.material
    WHERE ($1 OR (m.enabled AND base.enabled)) AND ($2::uuid IS NULL OR m.id=$2)) p";

async fn admin_catalog(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.configure").await?;
    let raw: String = sqlx::query_scalar(CATALOG)
        .bind(true)
        .bind(None::<Uuid>)
        .fetch_one(&db)
        .await?;
    let swatches: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(s ORDER BY s.label,s.id),'[]')::text FROM studio_color_swatches s",
    ).fetch_one(&db).await?;
    Ok(private(
        json!({"profiles":parse(&raw)?,"swatches":parse(&swatches)?}),
    ))
}

async fn catalog(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    owner(&db, &h).await?;
    let raw: String = sqlx::query_scalar(CATALOG)
        .bind(false)
        .bind(None::<Uuid>)
        .fetch_one(&db)
        .await?;
    Ok(private(parse(&raw)?))
}

async fn save_swatch(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Swatch>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let label = addresses::clean(&input.label, 80, false)?;
    if input.hex.len() != 7
        || !input.hex.starts_with('#')
        || !input.hex.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO studio_color_swatches(id,label,hex,enabled) VALUES($1,$2,$3,$4)
                ON CONFLICT(id) DO UPDATE SET label=excluded.label,hex=excluded.hex,enabled=excluded.enabled")
        .bind(input.id).bind(&label).bind(input.hex.to_ascii_lowercase()).bind(input.enabled).execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.material.swatch",
        json!({"id":input.id,"label":label,"enabled":input.enabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_profile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Profile>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let material = clean(&input.material, 80, false)?;
    let technology = addresses::clean(&input.technology, 80, false)?;
    let specification = clean(&input.specification, 1200, false)?;
    let premium = |cents| (0..=1_000_000).contains(&cents);
    if !premium(input.material_premium_cents)
        || !(1..=8).contains(&input.max_colors)
        || !(1..=32).contains(&input.colors.len())
        || !(1..=20).contains(&input.finishes.len())
        || input
            .colors
            .iter()
            .any(|color| !premium(color.premium_cents))
        || input
            .finishes
            .iter()
            .any(|finish| !premium(finish.premium_cents))
    {
        return Err(bad());
    }
    let colors = input
        .colors
        .iter()
        .map(|color| color.id)
        .collect::<HashSet<_>>();
    let mut finishes = HashSet::new();
    for finish in &input.finishes {
        let label = addresses::clean(&finish.label, 80, false)?;
        if label != finish.label || !finishes.insert(label.to_lowercase()) {
            return Err(bad());
        }
    }
    if colors.len() != input.colors.len() || input.max_colors as usize > colors.len() {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM studio_materials WHERE name=$1)")
            .bind(material)
            .fetch_one(&mut *tx)
            .await?;
    if !exists {
        return Err(MISSING);
    }
    if input.revision < 0 {
        return Err(bad());
    }
    let current: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM studio_production_profiles WHERE id=$1 FOR UPDATE",
    )
    .bind(input.id)
    .fetch_optional(&mut *tx)
    .await?;
    if current.unwrap_or(0) != input.revision {
        return Err(CHANGED);
    }
    let changed=sqlx::query(
        "INSERT INTO studio_production_profiles(id,material,technology,specification,material_premium_cents,max_colors,enabled)
         VALUES($1,$2,$3,$4,$5,$6,$7)
         ON CONFLICT(id) DO UPDATE SET material=excluded.material,technology=excluded.technology,
           specification=excluded.specification,material_premium_cents=excluded.material_premium_cents,
           max_colors=excluded.max_colors,enabled=excluded.enabled,revision=studio_production_profiles.revision+1
         WHERE studio_production_profiles.revision=$8",
    ).bind(input.id).bind(material).bind(&technology).bind(specification)
        .bind(input.material_premium_cents).bind(input.max_colors).bind(input.enabled).bind(input.revision)
        .execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    sqlx::query("DELETE FROM studio_profile_colors WHERE profile_id=$1")
        .bind(input.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM studio_profile_finishes WHERE profile_id=$1")
        .bind(input.id)
        .execute(&mut *tx)
        .await?;
    let added=sqlx::query(
        "INSERT INTO studio_profile_colors(profile_id,swatch_id,premium_cents)
         SELECT $1,s.id,c.premium_cents FROM jsonb_to_recordset($2::jsonb) AS c(id uuid,premium_cents integer)
          JOIN studio_color_swatches s ON s.id=c.id",
    ).bind(input.id).bind(encode(&json!(input.colors))?).execute(&mut *tx).await?;
    if added.rows_affected() != colors.len() as u64 {
        return Err(MISSING);
    }
    sqlx::query(
        "INSERT INTO studio_profile_finishes(profile_id,label,premium_cents)
                 SELECT $1,f.label,f.premium_cents FROM jsonb_to_recordset($2::jsonb)
                 AS f(label text,premium_cents integer)",
    )
    .bind(input.id)
    .bind(encode(&json!(input.finishes))?)
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "studio.material.profile",
        json!({"id":input.id,"material":material,"technology":technology}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SelectedProfile {
    id: Uuid,
    revision: i64,
    material: String,
    technology: String,
    specification: String,
    material_premium_cents: i32,
    max_colors: usize,
    colors: Vec<SelectedColor>,
    finishes: Vec<Finish>,
}

#[derive(Deserialize, Serialize)]
struct SelectedColor {
    id: Uuid,
    label: String,
    hex: String,
    premium_cents: i32,
}

async fn resolve(tx: &mut Tx<'_>, input: &Selection) -> Result<Value> {
    let raw: String = sqlx::query_scalar(CATALOG)
        .bind(false)
        .bind(input.profile)
        .fetch_one(&mut **tx)
        .await?;
    let profile = serde_json::from_str::<Vec<SelectedProfile>>(&raw)
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .next()
        .ok_or(UNAVAILABLE_OPTIONS)?;
    let unique = input.colors.iter().copied().collect::<HashSet<_>>();
    if unique.len() != input.colors.len() || !(1..=profile.max_colors).contains(&unique.len()) {
        return Err(UNAVAILABLE_OPTIONS);
    }
    let colors = profile
        .colors
        .iter()
        .filter(|color| unique.contains(&color.id))
        .collect::<Vec<_>>();
    if colors.len() != unique.len() {
        return Err(UNAVAILABLE_OPTIONS);
    }
    let finish = profile
        .finishes
        .iter()
        .find(|option| option.label == input.finish)
        .ok_or(UNAVAILABLE_OPTIONS)?;
    let unit_premium = profile.material_premium_cents
        + finish.premium_cents
        + colors.iter().map(|color| color.premium_cents).sum::<i32>();
    let color_names = colors
        .iter()
        .map(|color| color.label.to_lowercase())
        .collect::<Vec<_>>();
    let partner_count:i64=sqlx::query_scalar(
        "SELECT count(*) FROM manufacturing_partners p WHERE p.enabled AND NOT EXISTS (
            SELECT 1 FROM unnest($4::text[]) AS required(color) WHERE NOT EXISTS (
                SELECT 1 FROM manufacturing_partner_offers o
                JOIN manufacturing_partner_locations l ON l.id=o.location_id AND l.enabled
                WHERE o.partner_id=p.id AND o.enabled AND lower(o.material)=lower($1)
                  AND lower(o.technology)=lower($2) AND lower(o.finish)=lower($3) AND lower(o.color)=required.color))",
    ).bind(&profile.material).bind(&profile.technology).bind(&finish.label)
        .bind(color_names).fetch_one(&mut **tx).await?;
    Ok(json!({
        "profile":profile.id,"profile_revision":profile.revision,
        "material":profile.material,"technology":profile.technology,
        "description":profile.specification,"colors":colors,"finish":finish,
        "unit_premium_cents":unit_premium,"partners_listing_options":partner_count,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clear {
    revision: i64,
}

async fn clear(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
    Json(input): Json<Clear>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let p = projects::lock(&mut tx, project, user).await?;
    if p.revision != input.revision {
        return Err(CHANGED);
    }
    let changed = sqlx::query(
        "DELETE FROM studio_manufacturing_selections WHERE project_id=$1 AND version_id=$2",
    )
    .bind(project)
    .bind(version)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(MISSING);
    }
    sqlx::query("UPDATE studio_projects SET revision=revision+1,updated_at=now() WHERE id=$1")
        .bind(project)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn select(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(input): Json<Selection>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let p = projects::lock(&mut tx, project, user).await?;
    if p.revision != input.revision {
        return Err(CHANGED);
    }
    processing::approved_version(&mut tx, project, input.version).await?;
    let physical: bool=sqlx::query_scalar(
        "SELECT coalesce(geometry->>'coordinate_units'='mm',false) FROM studio_versions WHERE id=$1 AND project_id=$2",
    ).bind(input.version).bind(project).fetch_one(&mut *tx).await?;
    if !physical {
        return Err(UNAVAILABLE_OPTIONS);
    }
    let snapshot = resolve(&mut tx, &input).await?;
    sqlx::query(
        "INSERT INTO studio_manufacturing_selections(project_id,version_id,profile_id,snapshot)
         VALUES($1,$2,$3,$4::jsonb) ON CONFLICT(project_id,version_id) DO UPDATE
         SET profile_id=excluded.profile_id,snapshot=excluded.snapshot,updated_at=now()",
    )
    .bind(project)
    .bind(input.version)
    .bind(input.profile)
    .bind(encode(&snapshot)?)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE studio_projects SET revision=revision+1,updated_at=now() WHERE id=$1")
        .bind(project)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(private(snapshot))
}

pub(super) async fn selection(
    tx: &mut Tx<'_>,
    project: Uuid,
    version: Uuid,
) -> Result<Option<Value>> {
    let raw:Option<String>=sqlx::query_scalar(
        "SELECT snapshot::text FROM studio_manufacturing_selections WHERE project_id=$1 AND version_id=$2",
    ).bind(project).bind(version).fetch_optional(&mut **tx).await?;
    let Some(raw) = raw else { return Ok(None) };
    let stored = parse(&raw)?;
    let request=serde_json::from_value::<Selection>(json!({
        "revision":0,"version":version,"profile":stored["profile"],
        "colors":stored["colors"].as_array().ok_or(UNAVAILABLE)?.iter().map(|color|color["id"].clone()).collect::<Vec<_>>(),
        "finish":stored["finish"]["label"]
    })).map_err(|_| UNAVAILABLE)?;
    Ok(Some(resolve(tx, &request).await?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/manufacturing-options", get(catalog))
        .route(
            "/api/admin/studio/manufacturing-options",
            get(admin_catalog),
        )
        .route(
            "/api/admin/studio/manufacturing-options/swatch",
            post(save_swatch),
        )
        .route(
            "/api/admin/studio/manufacturing-options/profile",
            post(save_profile),
        )
        .route(
            "/api/studio/projects/{project}/manufacturing-options",
            post(select),
        )
        .route(
            "/api/studio/projects/{project}/versions/{version}/manufacturing-options",
            axum::routing::delete(clear),
        )
}

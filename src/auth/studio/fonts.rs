use super::*;
use axum::extract::{DefaultBodyLimit, Path};
use base64::{Engine, engine::general_purpose::STANDARD};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Use a licensed, single-face OpenType or TrueType outline font under 2 MiB.",
);

pub(super) fn face(bytes: &[u8]) -> Result<ttf_parser::Face<'_>> {
    if bytes.len() > MAX_BYTES || ttf_parser::fonts_in_collection(bytes).is_some() {
        return Err(INVALID);
    }
    let face = ttf_parser::Face::parse(bytes, 0).map_err(|_| INVALID)?;
    if face.tables().glyf.is_none() && face.tables().cff.is_none() {
        return Err(INVALID);
    }
    Ok(face)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    label: String,
    license: String,
    fabrication_rights_confirmed: bool,
    font_base64: String,
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Upload>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let label = clean(&input.label, 100, false)?;
    let license = clean(&input.license, 1000, false)?;
    if !input.fabrication_rights_confirmed || label.is_empty() || license.is_empty() {
        return Err(bad());
    }
    let bytes = STANDARD.decode(input.font_base64).map_err(|_| INVALID)?;
    let font = face(&bytes)?;
    if matches!(
        font.permissions(),
        Some(ttf_parser::Permissions::Restricted)
    ) {
        return Err(INVALID);
    }
    let id = Uuid::new_v4();
    let mut tx = db.begin().await?;
    sqlx::query("LOCK TABLE studio_print_fonts IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM studio_print_fonts")
        .fetch_one(&mut *tx)
        .await?;
    if count >= 40 {
        return Err(Error(
            StatusCode::CONFLICT,
            "The Studio font library is full.",
        ));
    }
    sqlx::query("INSERT INTO studio_print_fonts(id,label,license,contents,uploaded_by) VALUES($1,$2,$3,$4,$5)")
        .bind(id).bind(label).bind(license).bind(bytes).bind(actor).execute(&mut *tx).await?;
    audit(&mut tx, actor, "studio.font.upload", json!({"font":id})).await?;
    tx.commit().await?;
    Ok(private(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Availability {
    enabled: bool,
}

async fn availability(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Availability>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let mut tx = db.begin().await?;
    let changed = sqlx::query("UPDATE studio_print_fonts SET enabled=$2 WHERE id=$1")
        .bind(id)
        .bind(input.enabled)
        .execute(&mut *tx)
        .await?;
    if changed.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(
        &mut tx,
        actor,
        "studio.font.availability",
        json!({"font":id,"enabled":input.enabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.configure").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id',id,'label',label,'license',license,
            'enabled',enabled) ORDER BY label,id),'[]')::text FROM studio_print_fonts",
    )
    .fetch_one(&db)
    .await?;
    Ok(private(parse(&raw)?))
}

async fn customer_list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    owner(&db, &h).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id',id,'label',label) ORDER BY label,id),'[]')::text
         FROM studio_print_fonts WHERE enabled",
    ).fetch_one(&db).await?;
    Ok(private(parse(&raw)?))
}

pub(super) async fn lookup(db: &PgPool, id: Uuid) -> Result<Vec<u8>> {
    sqlx::query_scalar("SELECT contents FROM studio_print_fonts WHERE id=$1 AND enabled")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(MISSING)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/print-fonts", get(customer_list))
        .route(
            "/api/admin/studio/print-fonts",
            get(admin_list)
                .post(save)
                .layer(DefaultBodyLimit::max(2_810_000)),
        )
        .route(
            "/api/admin/studio/print-fonts/{id}",
            axum::routing::patch(availability),
        )
}

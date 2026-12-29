use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path},
    routing::put,
};
use sqlx::FromRow;
use std::io::Cursor;

pub(super) const MAX_MODEL: usize = 12 * 1024 * 1024;
const MAX_IMAGE: usize = 2 * 1024 * 1024;
const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "File type, size, or contents are unsupported",
);

#[derive(FromRow)]
pub(super) struct File {
    pub name: String,
    pub mime: String,
    pub contents: Vec<u8>,
}

pub(super) async fn reference(db: &PgPool, project: Uuid, id: Uuid) -> Result<provider::Reference> {
    let file:File=sqlx::query_as("SELECT name,mime,contents FROM studio_files WHERE project_id=$1 AND id=$2 AND kind='reference'")
        .bind(project).bind(id).fetch_optional(db).await?.ok_or(MISSING)?;
    Ok(provider::Reference {
        mime: file.mime,
        bytes: file.contents,
    })
}

pub(super) fn image_check(bytes: &[u8], mime: &str) -> Result<()> {
    if bytes.len() > MAX_IMAGE {
        return Err(INVALID);
    }
    let guess = image::guess_format(bytes).map_err(|_| INVALID)?;
    if !matches!(
        (guess, mime),
        (image::ImageFormat::Png, "image/png") | (image::ImageFormat::Jpeg, "image/jpeg")
    ) {
        return Err(INVALID);
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), guess);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2560);
    limits.max_image_height = Some(2560);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| INVALID)?;
    Ok(())
}

fn file_type(name: &str) -> Result<&'static str> {
    if name.len() > 100
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
    {
        return Err(INVALID);
    }
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Ok("image/png"),
        Some("jpg" | "jpeg") => Ok("image/jpeg"),
        Some("glb") => Ok("model/gltf-binary"),
        Some("gltf") => Ok("model/gltf+json"),
        Some("stl") => Ok("model/stl"),
        Some("obj") => Ok("model/obj"),
        Some("3mf") => Ok("model/3mf"),
        _ => Err(INVALID),
    }
}

pub(super) async fn store(
    tx: &mut Tx<'_>,
    project: Uuid,
    id: Uuid,
    kind: &str,
    file: File,
) -> Result<()> {
    let size: i64 = sqlx::query_scalar(
        "SELECT s.storage_bytes-coalesce((SELECT sum(octet_length(f.contents)) FROM studio_files f
         JOIN studio_projects p ON p.id=f.project_id WHERE p.user_id=base.user_id),0)
         FROM studio_projects base CROSS JOIN studio_settings s WHERE base.id=$1",
    )
    .bind(project)
    .fetch_one(&mut **tx)
    .await?;
    if file.contents.len() as i64 > size {
        return Err(Error(
            StatusCode::CONFLICT,
            "The Studio storage limit was reached",
        ));
    }
    sqlx::query(
        "INSERT INTO studio_files(id,project_id,kind,name,mime,contents) VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(project)
    .bind(kind)
    .bind(file.name)
    .bind(file.mime)
    .bind(file.contents)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) async fn version(
    tx: &mut Tx<'_>,
    project: &projects::Project,
    file: Uuid,
    job: Option<Uuid>,
    snapshot: Value,
    geometry: &geometry::Geometry,
) -> Result<Uuid> {
    let id = detached_version(
        tx,
        project.id,
        project.active_version,
        file,
        job,
        snapshot,
        geometry,
    )
    .await?;
    sqlx::query("UPDATE studio_projects SET active_version=$2,updated_at=now() WHERE id=$1")
        .bind(project.id)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(id)
}

pub(super) async fn detached_version(
    tx: &mut Tx<'_>,
    project: Uuid,
    parent: Option<Uuid>,
    file: Uuid,
    job: Option<Uuid>,
    snapshot: Value,
    geometry: &geometry::Geometry,
) -> Result<Uuid> {
    let room:bool=sqlx::query_scalar(
        "SELECT versions_limit>(SELECT count(*) FROM studio_versions WHERE project_id=$1) FROM studio_settings",
    ).bind(project).fetch_one(&mut **tx).await?;
    if !room {
        return Err(Error(
            StatusCode::CONFLICT,
            "The model version limit was reached",
        ));
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO studio_versions(id,project_id,file_id,parent_id,job_id,snapshot,geometry)
         VALUES($1,$2,$3,$4,$5,$6::jsonb,$7::jsonb)",
    )
    .bind(id)
    .bind(project)
    .bind(file)
    .bind(parent)
    .bind(job)
    .bind(encode(&snapshot)?)
    .bind(encode(geometry)?)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

pub(super) async fn decode_upload(
    h: &HeaderMap,
    bytes: Bytes,
    model_only: bool,
) -> Result<(File, Option<geometry::Geometry>)> {
    let name = clean(
        h.get("x-file-name")
            .and_then(|v| v.to_str().ok())
            .ok_or(INVALID)?,
        100,
        false,
    )?
    .to_owned();
    let mime = file_type(&name)?;
    if h.get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|declared| declared != mime && declared != "application/octet-stream")
    {
        return Err(INVALID);
    }
    if model_only && mime.starts_with("image/") {
        return Err(INVALID);
    }
    let mut stored = bytes.to_vec();
    let geom =
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Option<geometry::Geometry>)> {
            if mime.starts_with("image/") {
                image_check(&stored, mime)?;
                return Ok((stored, None));
            }
            let geometry_mime = if mime == "model/gltf+json" {
                stored = geometry::gltf_import::pack(&stored)?;
                "model/gltf-binary"
            } else {
                mime
            };
            let triangles = geometry::read(geometry_mime, &stored)?;
            let units = if mime == "model/3mf" {
                "mm"
            } else {
                "model units"
            };
            let output = geometry::analyse(&triangles, units)?;
            if geometry_mime != "model/gltf-binary" {
                stored = geometry::encode_glb(&triangles)?;
            }
            Ok((stored, Some(output)))
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
    let name = if geom.1.is_some() && mime != "model/gltf-binary" {
        format!("{}.glb", name.rsplit_once('.').unwrap().0)
    } else {
        name
    };
    Ok((
        File {
            name,
            mime: if geom.1.is_some() {
                "model/gltf-binary".into()
            } else {
                mime.into()
            },
            contents: geom.0,
        },
        geom.1,
    ))
}

async fn upload_with(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    bytes: Bytes,
    staff_upload: bool,
) -> Result<Response> {
    origin(&h)?;
    let (user, kind) = if staff_upload {
        staff::permission(&db, &h, "studio.review").await?;
        let user =
            sqlx::query_scalar("SELECT user_id FROM studio_projects WHERE id=$1 AND state='draft'")
                .bind(project)
                .fetch_optional(&db)
                .await?
                .ok_or(MISSING)?;
        (user, "design")
    } else {
        (owner(&db, &h).await?, "uploaded")
    };
    projects::owned(&db, project, user).await?;
    let (file, geometry) = decode_upload(&h, bytes, staff_upload).await?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let project = projects::lock(&mut tx, project, user).await?;
    if !staff_upload {
        let enabled: bool =
            sqlx::query_scalar("SELECT enabled AND (uploaded_models OR $1) FROM studio_settings")
                .bind(geometry.is_none())
                .fetch_one(&mut *tx)
                .await?;
        if !enabled {
            return Err(UNAVAILABLE);
        }
    }
    let id = Uuid::new_v4();
    let file_kind = if geometry.is_none() {
        "reference"
    } else {
        kind
    };
    store(&mut tx, project.id, id, file_kind, file).await?;
    let version_id = if let Some(geometry) = geometry {
        Some(
            version(
                &mut tx,
                &project,
                id,
                None,
                parse(&project.specification)?,
                &geometry,
            )
            .await?,
        )
    } else {
        None
    };
    tx.commit().await?;
    Ok(private(json!({"id":id,"version":version_id})))
}

async fn customer_upload(
    state: State<PgPool>,
    h: HeaderMap,
    p: Path<Uuid>,
    b: Bytes,
) -> Result<Response> {
    upload_with(state, h, p, b, false).await
}
async fn staff_upload(
    state: State<PgPool>,
    h: HeaderMap,
    p: Path<Uuid>,
    b: Bytes,
) -> Result<Response> {
    upload_with(state, h, p, b, true).await
}

async fn file_response(
    db: &PgPool,
    project: Uuid,
    id: Uuid,
    owner: Option<Uuid>,
) -> Result<Response> {
    let file:File=sqlx::query_as(
        "SELECT f.name,f.mime,f.contents FROM studio_files f JOIN studio_projects p ON p.id=f.project_id
         WHERE p.id=$1 AND f.id=$2 AND p.state<>'deleted'
           AND ($3::uuid IS NULL OR (p.user_id=$3 AND (f.kind IN ('reference','uploaded') OR EXISTS (
              SELECT 1 FROM studio_versions v JOIN studio_reviews r ON r.id=(SELECT max(id) FROM studio_reviews WHERE version_id=v.id)
              WHERE v.file_id=f.id AND r.decision='approved'))))",
    ).bind(project).bind(id).bind(owner).fetch_optional(db).await?.ok_or(MISSING)?;
    Ok((
        [
            ("content-type", file.mime.as_str()),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
            ("content-disposition", "inline"),
        ],
        file.contents,
    )
        .into_response())
}
async fn customer_file(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    file_response(&db, project, id, Some(owner(&db, &h).await?)).await
}
async fn staff_file(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    file_response(&db, project, id, None).await
}

async fn remove(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    projects::lock(&mut tx, project, user).await?;
    let removed=sqlx::query(
        "DELETE FROM studio_files f WHERE project_id=$1 AND id=$2 AND kind='reference' AND NOT EXISTS(
         SELECT 1 FROM studio_jobs j WHERE j.project_id=f.project_id AND
          j.snapshot->'references' @> jsonb_build_array(jsonb_build_object('id',f.id::text)))
         AND NOT EXISTS(SELECT 1 FROM studio_service_requests r WHERE r.project_id=f.project_id
          AND r.specification->>'professional_reference_id'=f.id::text)",
    ).bind(project).bind(id).execute(&mut *tx).await?;
    if removed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_version(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    projects::lock(&mut tx, project, user).await?;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM studio_versions WHERE project_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(project)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;

    let file: Uuid = sqlx::query_scalar(
        "DELETE FROM studio_versions WHERE id=$1 AND id IN (SELECT id FROM studio_removable_versions)
         RETURNING file_id",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(CHANGED)?;
    sqlx::query(
        "DELETE FROM studio_files WHERE project_id=$1 AND id=$2
         AND NOT EXISTS(SELECT 1 FROM studio_versions WHERE file_id=$2)",
    )
    .bind(project)
    .bind(file)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn restore(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    input: Option<Json<Branch>>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let current = projects::lock(&mut tx, project, user).await?;
    if input.is_some_and(|Json(request)| request.revision != current.revision) {
        return Err(CHANGED);
    }
    let changed=sqlx::query(
        "UPDATE studio_projects p SET active_version=v.id,
           specification=coalesce(v.snapshot->'specification',v.snapshot),revision=revision+1,updated_at=now()
         FROM studio_versions v WHERE p.id=$1 AND p.user_id=$2 AND p.state='draft'
           AND v.project_id=p.id AND v.id=$3",
    ).bind(project).bind(user).bind(id).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(MISSING);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Branch {
    revision: i64,
}

async fn branch(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Branch>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let mut p = projects::lock(&mut tx, project, user).await?;
    if p.revision != input.revision {
        return Err(CHANGED);
    }
    let (file, snapshot, geometry): (Uuid, String, String) = sqlx::query_as(
        "SELECT f.id,coalesce(v.snapshot->'specification',v.snapshot)::text,v.geometry::text
         FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
         WHERE v.project_id=$1 AND v.id=$2 AND v.geometry IS NOT NULL
           AND (f.kind='uploaded' OR EXISTS (
              SELECT 1 FROM studio_versions shared JOIN studio_reviews r
                ON r.id=(SELECT max(id) FROM studio_reviews WHERE version_id=shared.id)
              WHERE shared.project_id=v.project_id AND shared.file_id=f.id AND r.decision='approved'))",
    ).bind(project).bind(id).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let geometry = serde_json::from_str(&geometry).map_err(|_| UNAVAILABLE)?;
    p.active_version = Some(id);
    let branched = version(
        &mut tx,
        &p,
        file,
        None,
        json!({"specification":parse(&snapshot)?,"operation":"Branch model"}),
        &geometry,
    )
    .await?;
    sqlx::query(
        "UPDATE studio_projects SET specification=$2::jsonb,revision=revision+1 WHERE id=$1",
    )
    .bind(project)
    .bind(snapshot)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(private(json!({"version":branched})))
}

#[derive(Deserialize)]
struct Orientation {
    revision: i64,
    axis: geometry::Axis,
    quarter_turns: u8,
}

async fn orient(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Orientation>,
) -> Result<Response> {
    if !(1..=3).contains(&input.quarter_turns) {
        return Err(bad());
    }
    derive_geometry(
        db,
        h,
        (project, id),
        input.revision,
        "Oriented model.glb",
        false,
        move |contents, units| {
            geometry::rotate_glb(contents, input.axis, input.quarter_turns, units)
        },
    )
    .await
}

#[derive(Deserialize)]
struct Personalization {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    #[serde(flatten)]
    text: geometry::personalization::Text,
}

async fn personalize(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<Personalization>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Printable text.glb",
        input.preview_only,
        move |contents, units| geometry::personalization::apply(contents, units, &input.text),
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FontRelief {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    text: geometry::font_outline::Text,
}

async fn personalize_font(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<FontRelief>,
) -> Result<Response> {
    origin(&h)?;
    owner(&db, &h).await?;
    let font = fonts::lookup(&db, input.text.font).await?;
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Printable font relief.glb",
        input.preview_only,
        move |contents, units| geometry::font_outline::apply(contents, units, &font, &input.text),
    )
    .await
}

async fn derive_geometry(
    db: PgPool,
    h: HeaderMap,
    (project, id): (Uuid, Uuid),
    revision: i64,
    name: &'static str,
    preview_only: bool,
    operation: impl FnOnce(&[u8], &str) -> Result<(Vec<u8>, geometry::Geometry)> + Send + 'static,
) -> Result<Response> {
    derive_geometry_from(
        db,
        h,
        (project, id, None),
        revision,
        name,
        preview_only,
        move |contents, units, _| operation(contents, units),
    )
    .await
}

async fn derive_geometry_from(
    db: PgPool,
    h: HeaderMap,
    (project, id, operand): (Uuid, Uuid, Option<Uuid>),
    revision: i64,
    name: &'static str,
    preview_only: bool,
    operation: impl FnOnce(&[u8], &str, Option<&[u8]>) -> Result<(Vec<u8>, geometry::Geometry)>
    + Send
    + 'static,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    static GEOMETRY_EDITS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = GEOMETRY_EDITS.try_acquire().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Studio is processing other geometry edits",
        )
    })?;
    let (contents, units, saved, current_revision): (Vec<u8>, String, String, i64) = sqlx::query_as(
        "SELECT f.contents,coalesce(v.geometry->>'coordinate_units','model units'),
                coalesce(v.snapshot->'specification',v.snapshot)::text,p.revision
         FROM studio_versions v
         JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
         JOIN studio_projects p ON p.id=v.project_id
         WHERE p.id=$1 AND p.user_id=$2 AND p.state='draft' AND v.id=$3
           AND f.mime='model/gltf-binary'
           AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'",
    ).bind(project).bind(user).bind(id).fetch_optional(&db).await?.ok_or(MISSING)?;
    if current_revision != revision {
        return Err(CHANGED);
    }
    let secondary = if let Some(operand) = operand {
        if operand == id {
            return Err(bad());
        }
        let contents = sqlx::query_scalar::<_,Vec<u8>>(
            "SELECT f.contents FROM studio_versions v JOIN studio_files f
                  ON f.project_id=v.project_id AND f.id=v.file_id
             WHERE v.project_id=$1 AND v.id=$2 AND v.geometry->>'coordinate_units'='mm'
               AND f.mime='model/gltf-binary' AND octet_length(f.contents)<=8388608
               AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'",
        ).bind(project).bind(operand).fetch_optional(&db).await?.ok_or(MISSING)?;
        Some(contents)
    } else {
        None
    };
    let (contents, geometry) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation(&contents, &units, secondary.as_deref())
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    if preview_only {
        return Ok((
            [
                ("cache-control", "private, no-store"),
                ("content-type", "model/gltf-binary"),
            ],
            contents,
        )
            .into_response());
    }
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let mut p = projects::lock(&mut tx, project, user).await?;
    if p.revision != revision {
        return Err(CHANGED);
    }
    processing::approved_version(&mut tx, project, id).await?;
    if let Some(operand) = operand {
        processing::approved_version(&mut tx, project, operand).await?;
    }
    let file = Uuid::new_v4();
    store(
        &mut tx,
        project,
        file,
        "design",
        File {
            name: name.into(),
            mime: "model/gltf-binary".into(),
            contents,
        },
    )
    .await?;
    let mut spec = parse(&saved)?;
    if geometry.coordinate_units == "mm" {
        for (field, value) in ["width_mm", "height_mm", "depth_mm"]
            .into_iter()
            .zip(geometry.dimensions)
        {
            let mm = value.round();
            if (1. ..=10_000.).contains(&mm) {
                spec[field] = json!(mm as i32);
            } else {
                spec.as_object_mut().ok_or(INVALID)?.remove(field);
            }
        }
    }
    p.active_version = Some(id);
    let mut snapshot = json!({"specification":spec,"operation":name.trim_end_matches(".glb")});
    if let Some(operand) = operand {
        snapshot["geometry_operand"] = json!(operand);
    }
    let oriented = version(&mut tx, &p, file, None, snapshot, &geometry).await?;
    sqlx::query(
        "UPDATE studio_projects SET specification=$2::jsonb,revision=revision+1 WHERE id=$1",
    )
    .bind(project)
    .bind(encode(&spec)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(private(json!({"version":oriented})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SolidEdit {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    edit: geometry::solid::Edit,
}

async fn edit_solid(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<SolidEdit>,
) -> Result<Response> {
    derive_geometry_from(
        db,
        h,
        (source.0, source.1, input.edit.operand()),
        input.revision,
        "Solid edit.glb",
        input.preview_only,
        move |contents, units, secondary| {
            geometry::solid::apply(contents, units, input.edit, secondary)
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HollowModel {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    shell: geometry::solid::Shell,
}

async fn hollow_model(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<HollowModel>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Hollow rectangular model.glb",
        input.preview_only,
        move |contents, units| geometry::solid::hollow_solid(contents, units, input.shell),
    )
    .await
}

const LOGO_CONTOUR_BODY_LIMIT: usize = 352_000;

async fn preview_contours(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<geometry::artwork::Input>,
) -> Result<Response> {
    origin(&h)?;
    owner(&db, &h).await?;
    static EXTRACTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = EXTRACTION.try_acquire().map_err(|_| {
        Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Studio is processing other contour previews",
        )
    })?;
    let artwork = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        geometry::artwork::extract(&input)
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    Ok(private(json!(artwork)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContourRelief {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    edit: geometry::artwork::Relief,
}

async fn personalize_contours(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<ContourRelief>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Printable contour logo.glb",
        input.preview_only,
        move |contents, units| geometry::artwork::apply(contents, units, &input.edit),
    )
    .await
}

#[derive(Deserialize)]
struct LogoPersonalization {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    #[serde(flatten)]
    logo: geometry::personalization::Logo,
}

async fn personalize_logo(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<LogoPersonalization>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Printable logo.glb",
        input.preview_only,
        move |contents, units| geometry::personalization::apply_logo(contents, units, &input.logo),
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AffineEdit {
    revision: i64,
    #[serde(default)]
    preview_only: bool,
    edit: geometry::affine::Edit,
}

async fn edit_transform(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<AffineEdit>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Transformed model.glb",
        input.preview_only,
        move |contents, units| geometry::affine::apply(contents, units, input.edit),
    )
    .await
}

#[derive(Deserialize)]
struct PositionModel {
    revision: i64,
    #[serde(flatten)]
    placement: geometry::Placement,
}

async fn position_model(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(source): Path<(Uuid, Uuid)>,
    Json(input): Json<PositionModel>,
) -> Result<Response> {
    derive_geometry(
        db,
        h,
        source,
        input.revision,
        "Positioned model.glb",
        false,
        move |contents, units| geometry::position_glb(contents, input.placement, units),
    )
    .await
}

#[derive(Deserialize)]
struct Scale {
    width_mm: i32,
    height_mm: i32,
    depth_mm: i32,
}

async fn resize(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Scale>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let target = [input.width_mm, input.height_mm, input.depth_mm];
    if target.iter().any(|x| !(1..=10_000).contains(x)) {
        return Err(bad());
    }
    let file:File=sqlx::query_as(
        "SELECT f.name,f.mime,f.contents FROM studio_versions v JOIN studio_files f ON f.id=v.file_id
         JOIN studio_projects p ON p.id=v.project_id
         WHERE p.id=$1 AND v.id=$2 AND p.user_id=$3 AND p.active_version=v.id AND p.state='draft'
         AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'",
    ).bind(project).bind(id).bind(user).fetch_optional(&db).await?.ok_or(MISSING)?;
    let (contents, geometry) = tokio::task::spawn_blocking(move || -> Result<_> {
        let mut triangles = geometry::read(&file.mime, &file.contents)?;
        let model = geometry::analyse(&triangles, "model units")?;
        if model.dimensions.iter().any(|n| *n <= 0.) {
            return Err(INVALID);
        }
        let ratio = std::array::from_fn(|i| f64::from(target[i]) / model.dimensions[i]);
        geometry::transform(&mut triangles, ratio);
        Ok((
            geometry::encode_glb(&triangles)?,
            geometry::analyse(&triangles, "mm")?,
        ))
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let p = projects::lock(&mut tx, project, user).await?;
    if p.active_version != Some(id) {
        return Err(CHANGED);
    }
    let mut spec = parse(&p.specification)?;
    for (name, n) in ["width_mm", "height_mm", "depth_mm"]
        .into_iter()
        .zip(target)
    {
        spec[name] = json!(n);
    }
    let file = Uuid::new_v4();
    store(
        &mut tx,
        project,
        file,
        "design",
        File {
            name: "Scaled model.glb".into(),
            mime: "model/gltf-binary".into(),
            contents,
        },
    )
    .await?;
    let version = version(
        &mut tx,
        &p,
        file,
        None,
        json!({"specification":spec,"operation":"Scale model"}),
        &geometry,
    )
    .await?;
    sqlx::query(
        "UPDATE studio_projects SET specification=$2::jsonb,revision=revision+1 WHERE id=$1",
    )
    .bind(project)
    .bind(encode(&spec)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(private(json!({"version":version})))
}

pub(super) async fn cleanup(db: &PgPool) -> Result<()> {
    let mut tx = db.begin().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM studio_projects p CROSS JOIN studio_settings s
         WHERE p.state='deleted' AND p.updated_at<now()-make_interval(days=>s.retention_days)
         AND p.purged_at IS NULL
         AND NOT EXISTS(SELECT 1 FROM studio_service_requests WHERE project_id=p.id)
         AND NOT EXISTS(SELECT 1 FROM studio_versions v JOIN studio_digital_policies d ON d.version_id=v.id
                        WHERE v.project_id=p.id)
         ORDER BY p.updated_at LIMIT 5 FOR UPDATE OF p SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    if !ids.is_empty() {
        for query in [
            "UPDATE studio_projects SET active_version=NULL,specification='{}',summary='',catalog_snapshot=NULL,title='Deleted project',purged_at=now() WHERE id=ANY($1)",
            "DELETE FROM studio_reviews WHERE version_id IN (SELECT id FROM studio_versions WHERE project_id=ANY($1))",
            "DELETE FROM studio_versions WHERE project_id=ANY($1)",
            "DELETE FROM studio_files WHERE project_id=ANY($1)",
            "DELETE FROM studio_messages WHERE project_id=ANY($1)",
        ] {
            sqlx::query(query).bind(&ids).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE studio_jobs SET snapshot='{}',details=NULL WHERE project_id=ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/studio/projects/{project}/files",
            put(customer_upload).layer(DefaultBodyLimit::max(MAX_MODEL)),
        )
        .route(
            "/api/admin/studio/projects/{project}/files",
            put(staff_upload).layer(DefaultBodyLimit::max(MAX_MODEL)),
        )
        .route(
            "/api/studio/projects/{project}/files/{id}",
            get(customer_file).delete(remove),
        )
        .route(
            "/api/admin/studio/projects/{project}/files/{id}",
            get(staff_file),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}",
            axum::routing::delete(remove_version),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/restore",
            post(restore),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/branch",
            post(branch),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/orient",
            post(orient),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/transform",
            post(edit_transform).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/position",
            post(position_model),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/hollow",
            post(hollow_model).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/solid-edit",
            post(edit_solid).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/personalize",
            post(personalize),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/personalize-font",
            post(personalize_font).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/studio/logo-contours",
            post(preview_contours).layer(DefaultBodyLimit::max(LOGO_CONTOUR_BODY_LIMIT)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/personalize-contours",
            post(personalize_contours).layer(DefaultBodyLimit::max(LOGO_CONTOUR_BODY_LIMIT)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/personalize-logo",
            post(personalize_logo).layer(DefaultBodyLimit::max(25_000)),
        )
        .route(
            "/api/studio/projects/{project}/versions/{id}/resize",
            post(resize),
        )
}

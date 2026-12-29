use super::*;
use axum::{Extension, body::Bytes, extract::DefaultBodyLimit, routing::put};
use sqlx::{FromRow, Postgres, Transaction};
use std::io::Cursor;

const INSPECT: &str = "manufacturing.quality.inspect";
const MAX_PHOTO: usize = 2 * 1024 * 1024;
const INVALID_PHOTO: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Upload a JPEG or PNG photograph no larger than 2 MB and 2560 pixels per side",
);
const CLOSED: Error = Error(
    StatusCode::CONFLICT,
    "This inspection is closed or its evidence limit was reached",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Clone, Copy)]
enum Side {
    Staff,
    Partner,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Staff => "staff",
            Self::Partner => "partner",
        }
    }
}

#[derive(FromRow)]
struct Work {
    state: String,
    inspection_cycle: i64,
    quantity: i32,
}

#[derive(Deserialize)]
struct Inspection {
    id: Uuid,
    decision: String,
    notes: String,
    weight_g: Option<i32>,
    sample_quantity: Option<i32>,
    production_seconds: Option<i32>,
}

async fn scope(
    db: &PgPool,
    h: &HeaderMap,
    side: Side,
) -> Result<(Tx<'static>, Uuid, Option<Uuid>)> {
    let actor = match side {
        Side::Staff => staff::permission(db, h, INSPECT).await?,
        Side::Partner => customer(db, h).await?.0,
    };
    let mut tx = db.begin().await?;
    let partner = match side {
        Side::Staff => None,
        Side::Partner => Some(portal::scope(&mut tx, actor).await?),
    };
    Ok((tx, actor, partner))
}

async fn work(tx: &mut Tx<'_>, assignment: Uuid, partner: Option<Uuid>) -> Result<Work> {
    sqlx::query_as(
        "SELECT a.state,a.inspection_cycle,a.quantity FROM manufacturing_assignments a
        JOIN manufacturing_partner_offers o ON o.id=a.offer_id
        WHERE a.id=$1 AND ($2::uuid IS NULL OR (a.channel='portal' AND o.partner_id=$2))
        FOR UPDATE OF a",
    )
    .bind(assignment)
    .bind(partner)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

async fn list(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
) -> Result<Response> {
    let (mut tx, actor, partner) = scope(&db, &h, side).await?;
    let work = work(&mut tx, assignment, partner).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id',i.id,'source',i.source,'decision',i.decision,
            'notes',i.notes,'weight_g',i.weight_g,'sample_quantity',i.sample_quantity,'created_at',i.created_at,'cycle',i.inspection_cycle,
            'production_seconds',i.production_seconds,
            'can_upload',i.actor=$2 AND $3 AND i.inspection_cycle=$4,
            'photos',(SELECT coalesce(jsonb_agg(p.id ORDER BY p.created_at), '[]')
              FROM manufacturing_inspection_photos p WHERE p.inspection_id=i.id))
            ORDER BY i.created_at DESC,i.id),'[]')::text
        FROM manufacturing_inspections i WHERE i.assignment_id=$1",
    )
    .bind(assignment)
    .bind(actor)
    .bind(work.state == "quality_check")
    .bind(work.inspection_cycle)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn submit(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Inspection>,
) -> Result<StatusCode> {
    origin(&h)?;
    let notes = note_text(&input.notes, 1500, false)?;
    if !matches!(input.decision.as_str(), "pass" | "rework")
        || input
            .weight_g
            .is_some_and(|grams| !(1..=1000000).contains(&grams))
        || input
            .sample_quantity
            .is_some_and(|quantity| !(1..=10_000).contains(&quantity) || input.weight_g.is_none())
        || input
            .production_seconds
            .is_some_and(|seconds| !(1..=31_536_000).contains(&seconds))
    {
        return Err(bad());
    }
    let (mut tx, actor, partner) = scope(&db, &h, side).await?;
    let work = work(&mut tx, assignment, partner).await?;
    let previous: Option<bool> = sqlx::query_scalar(
        "SELECT assignment_id=$2 AND actor=$3 AND decision=$4 AND notes=$5 AND weight_g IS NOT DISTINCT FROM $6
            AND sample_quantity IS NOT DISTINCT FROM $7 AND production_seconds IS NOT DISTINCT FROM $8
        FROM manufacturing_inspections WHERE id=$1",
    )
    .bind(input.id)
    .bind(assignment)
    .bind(actor)
    .bind(&input.decision)
    .bind(&notes)
    .bind(input.weight_g)
    .bind(input.sample_quantity)
    .bind(input.production_seconds)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = previous {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CLOSED)
        };
    }
    if work.state != "quality_check" {
        return Err(CLOSED);
    }
    if input
        .sample_quantity
        .is_some_and(|quantity| quantity > work.quantity)
    {
        return Err(bad());
    }
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_inspections(id,assignment_id,inspection_cycle,source,decision,notes,weight_g,actor,sample_quantity,production_seconds)
        SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10
        WHERE (SELECT count(*) FROM manufacturing_inspections WHERE assignment_id=$2)<50
        ON CONFLICT DO NOTHING",
    )
    .bind(input.id)
    .bind(assignment)
    .bind(work.inspection_cycle)
    .bind(side.name())
    .bind(input.decision)
    .bind(notes)
    .bind(input.weight_g)
    .bind(actor)
    .bind(input.sample_quantity)
    .bind(input.production_seconds)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(CLOSED);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::auth) fn normalize_photo(bytes: &Bytes) -> Result<Vec<u8>> {
    let format = image::guess_format(bytes).map_err(|_| INVALID_PHOTO)?;
    if !matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Png) {
        return Err(INVALID_PHOTO);
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2560);
    limits.max_image_height = Some(2560);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let pixels = reader.decode().map_err(|_| INVALID_PHOTO)?.into_rgb8();
    let mut output = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 85)
        .encode_image(&pixels)
        .map_err(|_| INVALID_PHOTO)?;
    if output.len() > MAX_PHOTO {
        return Err(INVALID_PHOTO);
    }
    Ok(output)
}

async fn upload(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path((assignment, inspection, photo)): Path<(Uuid, Uuid, Uuid)>,
    bytes: Bytes,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor, partner) = scope(&db, &h, side).await?;
    let work = work(&mut tx, assignment, partner).await?;
    let cycle: i64 = sqlx::query_scalar(
        "SELECT inspection_cycle FROM manufacturing_inspections WHERE id=$1 AND assignment_id=$2 AND actor=$3",
    )
    .bind(inspection)
    .bind(assignment)
    .bind(actor)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let fingerprint = ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .to_vec();
    let previous: Option<bool> = sqlx::query_scalar(
        "SELECT inspection_id=$2 AND original_digest=$3 FROM manufacturing_inspection_photos WHERE id=$1",
    )
    .bind(photo)
    .bind(inspection)
    .bind(&fingerprint)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = previous {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CLOSED)
        };
    }
    if work.state != "quality_check" || cycle != work.inspection_cycle {
        return Err(CLOSED);
    }
    let contents = tokio::task::spawn_blocking(move || normalize_photo(&bytes))
        .await
        .map_err(|_| INVALID_PHOTO)??;
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_inspection_photos(id,inspection_id,contents,original_digest,actor)
        SELECT $1,$2,$3,$4,$5 WHERE (SELECT count(*) FROM manufacturing_inspection_photos WHERE inspection_id=$2)<4
            AND (SELECT count(*) FROM manufacturing_inspection_photos p JOIN manufacturing_inspections i
                ON i.id=p.inspection_id WHERE i.assignment_id=$6)<16
        ON CONFLICT DO NOTHING",
    )
    .bind(photo)
    .bind(inspection)
    .bind(contents)
    .bind(fingerprint)
    .bind(actor)
    .bind(assignment)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(CLOSED);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn download(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path((assignment, inspection, photo)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Response> {
    let (mut tx, _, partner) = scope(&db, &h, side).await?;
    work(&mut tx, assignment, partner).await?;
    let contents: Vec<u8> = sqlx::query_scalar(
        "SELECT p.contents FROM manufacturing_inspection_photos p JOIN manufacturing_inspections i ON i.id=p.inspection_id
        WHERE p.id=$1 AND i.id=$2 AND i.assignment_id=$3",
    )
    .bind(photo)
    .bind(inspection)
    .bind(assignment)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    tx.commit().await?;
    Ok((
        [
            ("content-type", "image/jpeg"),
            ("content-disposition", "attachment; filename=inspection.jpg"),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        contents,
    )
        .into_response())
}

fn scoped_routes(prefix: &str, side: Side) -> Router<PgPool> {
    let resource = format!("{prefix}/{{assignment}}/inspections");
    Router::new()
        .route(&resource, get(list).post(submit))
        .route(
            &format!("{resource}/{{inspection}}/photos/{{photo}}"),
            get(download).merge(put(upload).layer(DefaultBodyLimit::max(MAX_PHOTO))),
        )
        .layer(Extension(side))
}

pub(super) fn routes() -> Router<PgPool> {
    scoped_routes("/api/admin/manufacturing/assignments", Side::Staff).merge(scoped_routes(
        "/api/manufacturing/partner/assignments",
        Side::Partner,
    ))
}

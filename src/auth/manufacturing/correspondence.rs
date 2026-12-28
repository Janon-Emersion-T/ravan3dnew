use super::*;
use axum::{Extension, extract::Query};
use sqlx::{Postgres, Transaction};

const MANAGE_MESSAGES: &str = "manufacturing.messages.manage";
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "The message identifier is already in use",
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

#[derive(Deserialize)]
struct Before {
    before: Option<i64>,
}

#[derive(Deserialize)]
struct Message {
    id: Uuid,
    body: String,
}

#[derive(Deserialize)]
struct Read {
    through: i64,
}

async fn scope(
    db: &PgPool,
    h: &HeaderMap,
    side: Side,
    assignment: Uuid,
) -> Result<(Tx<'static>, Uuid)> {
    let actor = match side {
        Side::Staff => staff::permission(db, h, MANAGE_MESSAGES).await?,
        Side::Partner => customer(db, h).await?.0,
    };
    let mut tx = db.begin().await?;
    let partner = match side {
        Side::Staff => None,
        Side::Partner => Some(portal::scope(&mut tx, actor).await?),
    };
    sqlx::query_scalar::<_, Uuid>(
        "SELECT a.id FROM manufacturing_assignments a JOIN manufacturing_partner_offers f ON f.id=a.offer_id
         WHERE a.id=$1 AND ($2::uuid IS NULL OR (f.partner_id=$2 AND a.channel='portal')) FOR NO KEY UPDATE OF a",
    )
    .bind(assignment).bind(partner).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    Ok((tx, actor))
}

async fn list(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Query(query): Query<Before>,
) -> Result<Response> {
    let (mut tx, _) = scope(&db, &h, side, assignment).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(m) ORDER BY sequence),'[]')::text FROM (
            SELECT sequence,side,body,created_at FROM manufacturing_assignment_messages
            WHERE assignment_id=$1 AND ($2::bigint IS NULL OR sequence<$2)
            ORDER BY sequence DESC LIMIT 50
         ) m",
    )
    .bind(assignment)
    .bind(query.before)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn post_message(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Message>,
) -> Result<StatusCode> {
    origin(&h)?;
    let body = note_text(&input.body, 2000, false)?;
    let (mut tx, actor) = scope(&db, &h, side, assignment).await?;
    let result = sqlx::query(
        "INSERT INTO manufacturing_assignment_messages(id,assignment_id,side,actor,body) VALUES($1,$2,$3,$4,$5)
        ON CONFLICT(id) DO UPDATE SET id=excluded.id
        WHERE manufacturing_assignment_messages.assignment_id=excluded.assignment_id
          AND manufacturing_assignment_messages.actor=excluded.actor
          AND manufacturing_assignment_messages.side=excluded.side
          AND manufacturing_assignment_messages.body=excluded.body",
    )
    .bind(input.id).bind(assignment).bind(side.name()).bind(actor).bind(body).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    if matches!(side, Side::Staff) {
        notifications::for_partner(
            &mut tx,
            assignment,
            "partner_message",
            format!("partner_message:{}", input.id),
            "message",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mark_read(
    State(db): State<PgPool>,
    Extension(side): Extension<Side>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Read>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor) = scope(&db, &h, side, assignment).await?;
    sqlx::query(
        "INSERT INTO manufacturing_message_reads(assignment_id,user_id,through)
         SELECT assignment_id,$2,sequence FROM manufacturing_assignment_messages WHERE assignment_id=$1 AND sequence=$3
         ON CONFLICT(assignment_id,user_id) DO UPDATE SET through=greatest(manufacturing_message_reads.through,excluded.through)",
    )
    .bind(assignment).bind(actor).bind(input.through).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn scoped_routes(prefix: &str, side: Side) -> Router<PgPool> {
    let route = format!("{prefix}/{{assignment}}/messages");
    Router::new()
        .route(&route, get(list).post(post_message))
        .route(&format!("{route}/read"), post(mark_read))
        .layer(Extension(side))
}

pub(super) fn routes() -> Router<PgPool> {
    scoped_routes("/api/admin/manufacturing/assignments", Side::Staff).merge(scoped_routes(
        "/api/manufacturing/partner/assignments",
        Side::Partner,
    ))
}

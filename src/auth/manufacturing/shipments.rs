use super::*;
use axum::Extension;
use sqlx::{FromRow, Postgres, Transaction};

const MANAGE_SHIPMENTS: &str = "manufacturing.shipments.manage";
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "This assignment cannot dispatch that quantity",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Clone, Copy)]
enum Channel {
    Staff,
    Portal,
}

#[derive(Deserialize)]
struct Dispatch {
    id: Uuid,
    quantity: i32,
    carrier: String,
    tracking_number: String,
    tracking_url: Option<String>,
}

#[derive(FromRow)]
struct Work {
    order_id: Uuid,
    state: String,
    destination: String,
    quantity: i32,
}

async fn scope(
    db: &PgPool,
    h: &HeaderMap,
    channel: Channel,
) -> Result<(Tx<'static>, Uuid, Option<Uuid>)> {
    let actor = match channel {
        Channel::Staff => staff::permission(db, h, MANAGE_SHIPMENTS).await?,
        Channel::Portal => customer(db, h).await?.0,
    };
    let mut tx = db.begin().await?;
    let partner = match channel {
        Channel::Staff => None,
        Channel::Portal => Some(portal::scope(&mut tx, actor).await?),
    };
    Ok((tx, actor, partner))
}

async fn lock(
    tx: &mut Tx<'_>,
    assignment: Uuid,
    partner: Option<Uuid>,
    dispatch: bool,
) -> Result<Work> {
    let order: Uuid = sqlx::query_scalar(
        "SELECT r.order_id FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id
         JOIN manufacturing_partner_offers f ON f.id=a.offer_id WHERE a.id=$1
         AND ($2::uuid IS NULL OR (f.partner_id=$2 AND a.channel='portal'))",
    )
    .bind(assignment)
    .bind(partner)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)?;
    let status: String =
        sqlx::query_scalar("SELECT status FROM commerce_orders WHERE id=$1 FOR UPDATE")
            .bind(order)
            .fetch_one(&mut **tx)
            .await?;
    if dispatch && (status != "paid" || orders::fulfillment_held(tx, order).await?) {
        return Err(CONFLICT);
    }
    Ok(sqlx::query_as(
        "SELECT r.order_id,a.state,a.destination,r.quantity FROM manufacturing_assignments a
         JOIN manufacturing_requests r ON r.id=a.request_id WHERE a.id=$1 FOR UPDATE OF a",
    )
    .bind(assignment)
    .fetch_one(&mut **tx)
    .await?)
}

async fn list(
    State(db): State<PgPool>,
    Extension(channel): Extension<Channel>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
) -> Result<Response> {
    let (mut tx, _, partner) = scope(&db, &h, channel).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('quantity',r.quantity,'destination',a.destination,'can_dispatch',
           a.state='ready' AND a.destination IN ('ravan','direct'),
           'address',CASE WHEN a.destination='direct' AND a.state IN ('accepted','preparation','printing','post_processing',
                      'quality_check','rework','packaging','ready','dispatched','delivered')
                      AND sale.status='paid' AND NOT EXISTS(
                        SELECT 1 FROM commerce_refunds WHERE order_id=sale.id AND status IN ('initiating','pending','requires_action'))
                      AND (sale.total_cents=0 OR sale.total_cents>(SELECT coalesce(sum(amount_cents),0) FROM commerce_refunds
                          WHERE order_id=sale.id AND status='succeeded'))
               THEN jsonb_build_object('recipient',sale.delivery_snapshot#>>'{shipping_address,recipient}',
                    'line1',sale.delivery_snapshot#>>'{shipping_address,line1}',
                    'line2',sale.delivery_snapshot#>>'{shipping_address,line2}',
                    'city',sale.delivery_snapshot#>>'{shipping_address,city}',
                    'province',sale.delivery_snapshot#>>'{shipping_address,province}',
                    'postal_code',sale.delivery_snapshot#>>'{shipping_address,postal_code}') ELSE NULL END,
           'shipments',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',s.id,'quantity',s.quantity,
             'carrier',s.carrier,'tracking_number',s.tracking_number,'tracking_url',s.tracking_url,
             'dispatched_at',s.dispatched_at,'delivered_at',s.delivered_at) ORDER BY s.dispatched_at,s.id),'[]')
             FROM manufacturing_shipments s WHERE s.assignment_id=a.id)
         )::text FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id
         JOIN commerce_orders sale ON sale.id=r.order_id JOIN manufacturing_partner_offers f ON f.id=a.offer_id
         WHERE a.id=$1 AND ($2::uuid IS NULL OR (f.partner_id=$2 AND a.channel='portal'))",
    )
    .bind(assignment)
    .bind(partner)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn dispatch(
    State(db): State<PgPool>,
    Extension(channel): Extension<Channel>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Dispatch>,
) -> Result<StatusCode> {
    origin(&h)?;
    let carrier = addresses::clean(&input.carrier, 100, false)?;
    let tracking = addresses::clean(&input.tracking_number, 140, false)?;
    let url = delivery::tracking::tracking_url(input.tracking_url)?;
    if input.quantity <= 0 {
        return Err(bad());
    }
    let (mut tx, actor, partner) = scope(&db, &h, channel).await?;
    let work = lock(&mut tx, assignment, partner, true).await?;
    let duplicate: Option<bool> = sqlx::query_scalar(
        "SELECT assignment_id=$2 AND quantity=$3 AND carrier=$4 AND tracking_number=$5 AND tracking_url IS NOT DISTINCT FROM $6
         FROM manufacturing_shipments WHERE id=$1",
    )
    .bind(input.id).bind(assignment).bind(input.quantity).bind(&carrier).bind(&tracking).bind(&url)
    .fetch_optional(&mut *tx).await?;
    if let Some(same) = duplicate {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    if work.state != "ready" || !matches!(work.destination.as_str(), "ravan" | "direct") {
        return Err(CONFLICT);
    }
    let shipped: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(quantity),0) FROM manufacturing_shipments WHERE assignment_id=$1",
    )
    .bind(assignment)
    .fetch_one(&mut *tx)
    .await?;
    let total = shipped + i64::from(input.quantity);
    if total > i64::from(work.quantity) {
        return Err(CONFLICT);
    }
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_shipments(id,assignment_id,quantity,carrier,tracking_number,tracking_url,dispatched_by)
         VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
    )
    .bind(input.id).bind(assignment).bind(input.quantity).bind(carrier).bind(tracking).bind(url).bind(actor)
    .execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    if total == i64::from(work.quantity) {
        shipment_stage(&mut tx, assignment, actor, "dispatched").await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delivered(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((assignment, shipment)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor, _) = scope(&db, &h, Channel::Staff).await?;
    let work = lock(&mut tx, assignment, None, false).await?;
    let delivered: bool = sqlx::query_scalar(
        "SELECT delivered_at IS NOT NULL FROM manufacturing_shipments WHERE id=$1 AND assignment_id=$2",
    )
    .bind(shipment)
    .bind(assignment)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    if delivered {
        return Ok(StatusCode::NO_CONTENT);
    }
    sqlx::query(
        "UPDATE manufacturing_shipments SET delivered_at=now(),delivered_by=$2 WHERE id=$1",
    )
    .bind(shipment)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    let received: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(quantity),0) FROM manufacturing_shipments WHERE assignment_id=$1 AND delivered_at IS NOT NULL",
    )
    .bind(assignment)
    .fetch_one(&mut *tx)
    .await?;
    if received == i64::from(work.quantity) {
        shipment_stage(&mut tx, assignment, actor, "delivered").await?;
        if work.destination == "direct" && !orders::fulfillment_held(&mut tx, work.order_id).await?
        {
            let all_delivered: bool = sqlx::query_scalar(
                "SELECT o.status='paid' AND o.delivery_method='shipping' AND NOT EXISTS(
                    SELECT 1 FROM commerce_order_lines l WHERE l.order_id=o.id AND NOT EXISTS(
                        SELECT 1 FROM manufacturing_requests r JOIN manufacturing_assignments a ON a.request_id=r.id
                        WHERE r.order_line_id=l.id AND a.destination='direct' AND a.state IN ('delivered','completed')))
                 FROM commerce_orders o WHERE o.id=$1",
            )
            .bind(work.order_id)
            .fetch_one(&mut *tx)
            .await?;
            if all_delivered {
                orders::set_status(&mut tx, work.order_id, "fulfilled", Some(actor)).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn shipment_stage(tx: &mut Tx<'_>, id: Uuid, actor: Uuid, state: &str) -> Result<()> {
    sqlx::query("UPDATE manufacturing_assignments SET state=$2,updated_at=now(),progress_revision=progress_revision+1 WHERE id=$1")
        .bind(id).bind(state).execute(&mut **tx).await?;
    manual::add_event(tx, id, state, "", actor).await
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/shipments",
            get(list).post(dispatch),
        )
        .layer(Extension(Channel::Staff))
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/shipments/{shipment}/delivered",
            post(delivered),
        )
        .merge(
            Router::new()
                .route(
                    "/api/manufacturing/partner/assignments/{assignment}/shipments",
                    get(list).post(dispatch),
                )
                .layer(Extension(Channel::Portal)),
        )
}

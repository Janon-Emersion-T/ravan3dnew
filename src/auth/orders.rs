use super::*;
use axum::extract::{Path, Query};
use serde_json::Value;
use sqlx::{Postgres, Transaction};

#[derive(Deserialize)]
struct Paging {
    page: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    ConfirmPayment,
    Fulfill,
    Cancel,
}

async fn summaries(db: &PgPool, owner: Option<Uuid>, page: i64) -> Result<Json<Value>> {
    if !(1..=10_000).contains(&page) {
        return Err(bad());
    }
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(json_agg(summary ORDER BY created_at DESC, id), '[]')::text FROM (
            SELECT id, status, currency, total_cents, created_at, expires_at, delivery_method, payment_method
            FROM commerce_orders WHERE ($1::uuid IS NULL OR user_id = $1)
            ORDER BY created_at DESC, id LIMIT 26 OFFSET $2
         ) summary",
    )
    .bind(owner)
    .bind((page - 1) * 25)
    .fetch_one(db)
    .await?;
    let mut rows: Vec<Value> = serde_json::from_str(&raw).map_err(|_| bad())?;
    let has_more = rows.len() > 25 && page < 10_000;
    rows.truncate(25);
    Ok(Json(
        json!({"items": rows, "page": page, "has_more": has_more}),
    ))
}

pub(super) async fn order_detail(
    db: &PgPool,
    owner: Option<Uuid>,
    id: Uuid,
) -> Result<Json<Value>> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'id', o.id, 'status', o.status, 'currency', o.currency, 'payment_method', o.payment_method,
            'delivery_method', o.delivery_method, 'subtotal_cents', o.subtotal_cents,
            'verified_manual_cents',coalesce((SELECT t.received_cents FROM commerce_manual_payment_totals t WHERE t.order_id=o.id),0),
            'manual_receipts',CASE WHEN $2::uuid IS NULL THEN (SELECT coalesce(jsonb_agg(jsonb_build_object(
                'id',r.id,'amount_cents',r.amount_cents,'reference',r.reference,'recorded_at',r.recorded_at,
                'reversed_at',x.recorded_at,'reason',x.reason) ORDER BY r.recorded_at,r.id),'[]')
                FROM commerce_manual_receipts r LEFT JOIN commerce_manual_receipt_reversals x ON x.receipt_id=r.id
                WHERE r.order_id=o.id) END,
            'tax_cents', o.tax_cents, 'total_cents', o.total_cents, 'location', o.location,
            'shipping_cents',o.shipping_cents,'delivery',o.delivery_snapshot,'design_stage',o.design_stage,
            'checkout_tax_evidence',o.checkout_tax_evidence,
            'stripe_attempted',EXISTS(SELECT 1 FROM commerce_payables p WHERE p.order_id=o.id),
            'stripe_eligible',EXISTS(SELECT 1 FROM commerce_payables p WHERE p.order_id=o.id) OR commerce_payment_allowed(o.id,'stripe'),
            'shipment',(SELECT to_jsonb(s)-'order_id' FROM commerce_shipments s WHERE s.order_id=o.id),
            'instructions', CASE WHEN o.payment_method='stripe' AND o.delivery_method<>'collection' THEN '' ELSE o.instructions END, 'expires_at', o.expires_at, 'created_at', o.created_at,
            'partner_shipments', (SELECT coalesce(jsonb_agg(jsonb_build_object('quantity',s.quantity,
                'carrier',s.carrier,'tracking_number',s.tracking_number,'tracking_url',s.tracking_url,
                'dispatched_at',s.dispatched_at,'delivered_at',s.delivered_at) ORDER BY s.dispatched_at,s.id),'[]')
                FROM manufacturing_requests r
                JOIN manufacturing_assignments a ON a.request_id=r.id AND a.destination='direct'
                JOIN manufacturing_shipments s ON s.assignment_id=a.id WHERE r.order_id=o.id),
            'manufacturing', (SELECT coalesce(jsonb_agg(jsonb_build_object('state',CASE WHEN a.destination='ravan'
                AND a.state IN ('dispatched','delivered') THEN a.state||'_ravan' ELSE a.state END,
                'estimated_completion',a.estimated_completion,'item',coalesce(l.specification->>'name',l.origin),
                'quantity',a.quantity)
                ORDER BY l.id,a.issued_at,a.id),'[]') FROM manufacturing_requests r
                JOIN commerce_order_lines l ON l.id=r.order_line_id JOIN manufacturing_assignments a ON a.request_id=r.id
                WHERE r.order_id=o.id AND a.state NOT IN ('rejected','cancelled')),
            'manufacturing_totals',(SELECT coalesce(jsonb_agg(jsonb_build_object(
                'item',coalesce(l.specification->>'name',l.origin),'ordered_quantity',p.ordered_quantity,
                'allocated_quantity',p.allocated_quantity,'completed_quantity',p.completed_quantity,
                'shipped_quantity',p.shipped_quantity,'delivered_quantity',p.delivered_quantity)
                ORDER BY l.id),'[]') FROM commerce_order_lines l
                JOIN manufacturing_line_progress p ON p.order_line_id=l.id WHERE l.order_id=o.id),
            'items', coalesce((
                SELECT jsonb_agg(jsonb_build_object(
                    'id', l.id, 'quote_purchase_id', l.quote_purchase_id, 'checkout_tax_evidence', l.checkout_tax_evidence,
                    'product_id', l.product_id, 'variant_id', l.variant_id, 'origin', l.origin,
                    'unit_cents', l.unit_cents, 'quantity', l.quantity, 'specification', l.specification,
                    'stock_locations', CASE WHEN $2::uuid IS NULL AND l.stock_reserved THEN (
                        SELECT coalesce(jsonb_agg(jsonb_build_object('name',s.name,'quantity',r.quantity)
                            ORDER BY s.name,s.id),'[]')
                        FROM finished_stock_location_reservations r JOIN finished_stock_locations s ON s.id=r.location_id
                        WHERE r.order_line_id=l.id
                    ) END
                ) ORDER BY l.id)
                FROM commerce_order_lines l WHERE l.order_id = o.id
            ), '[]'::jsonb)
         )::text FROM commerce_orders o WHERE o.id = $1 AND ($2::uuid IS NULL OR o.user_id = $2)",
    )
    .bind(id)
    .bind(owner)
    .fetch_optional(db)
    .await?;
    let raw = raw.ok_or(Error(StatusCode::NOT_FOUND, "Order unavailable"))?;
    let mut data: Value = serde_json::from_str(&raw).map_err(|_| bad())?;
    data["stripe_livemode"] = json!(payments::stripe_livemode());
    data["stripe_online"] = json!(
        owner.is_some()
            && data["status"] == "awaiting_payment"
            && data["verified_manual_cents"] == 0
            && data["stripe_eligible"] == true
            && data["total_cents"]
                .as_i64()
                .is_some_and(|cents| (50..=99_999_999).contains(&cents))
            && (data["stripe_attempted"] == true
                || data["expires_at"]
                    .as_str()
                    .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                    .is_some_and(|v| v > chrono::Utc::now() + chrono::Duration::minutes(33)))
            && payments::available(db).await?
    );
    if let Some(fields) = data.as_object_mut() {
        fields.remove("stripe_eligible");
        fields.remove("stripe_attempted");
    }
    data["refunds"] = payments::refunds::history(db, id, owner.is_none()).await?;
    Ok(Json(data))
}

async fn customer_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(query): Query<Paging>,
) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    Ok((
        [("cache-control", "no-store")],
        summaries(&db, Some(user), query.page.unwrap_or(1)).await?,
    )
        .into_response())
}

async fn customer_detail(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let (user, _, _) = customer(&db, &h).await?;
    Ok((
        [("cache-control", "no-store")],
        order_detail(&db, Some(user), id).await?,
    )
        .into_response())
}

async fn staff_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(query): Query<Paging>,
) -> Result<Response> {
    staff::permission(&db, &h, "orders.manage").await?;
    Ok((
        [("cache-control", "no-store")],
        summaries(&db, None, query.page.unwrap_or(1)).await?,
    )
        .into_response())
}

async fn staff_detail(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "orders.manage").await?;
    let Json(mut data) = order_detail(&db, None, id).await?;
    let can_verify = optional_permission(&db, &h, "payments.confirm").await?;
    let can_reconcile = optional_permission(&db, &h, "payments.reconcile").await?;
    data["can_verify_payment"] = json!(can_verify);
    data["can_refund"] = json!(optional_permission(&db, &h, "payments.refund").await?);
    data["can_reconcile"] = json!(can_reconcile);
    if !can_verify && !can_reconcile {
        data["manual_receipts"] = Value::Null;
    }
    Ok(([("cache-control", "no-store")], Json(data)).into_response())
}

async fn optional_permission(db: &PgPool, h: &HeaderMap, name: &str) -> Result<bool> {
    match staff::permission(db, h, name).await {
        Ok(_) => Ok(true),
        Err(Error(StatusCode::UNAUTHORIZED, _)) => Ok(false),
        Err(error) => Err(error),
    }
}

async fn restore(tx: &mut Transaction<'_, Postgres>, order: Uuid) -> Result<()> {
    // Match checkout's lock order before changing both inventories.
    sqlx::query(
        "SELECT p.id FROM catalog_products p
         WHERE EXISTS (SELECT 1 FROM commerce_order_lines l
                       WHERE l.product_id = p.id AND l.order_id = $1 AND l.stock_reserved)
         ORDER BY p.id FOR UPDATE",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        "SELECT v.id FROM catalog_product_variants v
         WHERE EXISTS (SELECT 1 FROM commerce_order_lines l
                       WHERE l.variant_id = v.id AND l.order_id = $1 AND l.stock_reserved)
         ORDER BY v.id FOR UPDATE",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE catalog_products p SET stock = p.stock + l.quantity
         FROM (SELECT product_id,sum(quantity)::integer AS quantity FROM commerce_order_lines
               WHERE order_id=$1 AND stock_reserved AND variant_id IS NULL GROUP BY product_id) l
         WHERE l.product_id = p.id",
    )
    .bind(order)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE catalog_product_variants v SET stock = v.stock + l.quantity
         FROM (SELECT variant_id,sum(quantity)::integer AS quantity FROM commerce_order_lines
               WHERE order_id=$1 AND stock_reserved AND variant_id IS NOT NULL GROUP BY variant_id) l
         WHERE l.variant_id = v.id",
    )
    .bind(order)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO finished_stock_location_balances(location_id,product_id,variant_id,quantity)
         SELECT r.location_id,l.product_id,l.variant_id,sum(r.quantity)::integer
         FROM finished_stock_location_reservations r JOIN commerce_order_lines l ON l.id=r.order_line_id
         WHERE l.order_id=$1 GROUP BY r.location_id,l.product_id,l.variant_id
         ON CONFLICT(location_id,product_id,variant_id)
         DO UPDATE SET quantity=finished_stock_location_balances.quantity+excluded.quantity",
    )
    .bind(order)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) async fn transition(
    db: &PgPool,
    id: Uuid,
    action: Action,
    actor: Uuid,
    owner: Option<Uuid>,
) -> Result<()> {
    let mut tx = db.begin().await?;
    let current: Option<(String, bool, String, String)> = sqlx::query_as(
        "SELECT status, expires_at <= clock_timestamp(), payment_method, delivery_method FROM commerce_orders
         WHERE id = $1 AND ($2::uuid IS NULL OR user_id = $2) FOR UPDATE",
    )
    .bind(id)
    .bind(owner)
    .fetch_optional(&mut *tx)
    .await?;
    let (status, overdue, method, delivery) =
        current.ok_or(Error(StatusCode::NOT_FOUND, "Order unavailable"))?;
    if method == "stripe" && matches!(action, Action::ConfirmPayment | Action::Cancel) {
        return Err(Error(
            StatusCode::CONFLICT,
            "Manage this payment through Stripe",
        ));
    }
    if status == "awaiting_payment"
        && matches!(action, Action::ConfirmPayment | Action::Cancel)
        && payments::manual::received(&mut tx, id).await? > 0
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Review the verified manual receipts first",
        ));
    }
    let next = match (action, status.as_str(), overdue) {
        (Action::ConfirmPayment, "awaiting_payment", false) => "paid",
        (Action::Fulfill, "paid", _) => "fulfilled",
        (Action::Cancel, "awaiting_payment", _) => "cancelled",
        (Action::ConfirmPayment, "paid" | "fulfilled", _)
        | (Action::Fulfill, "fulfilled", _)
        | (Action::Cancel, "cancelled" | "expired", _) => return Ok(()),
        _ => {
            return Err(Error(
                StatusCode::CONFLICT,
                "This order cannot use that action",
            ));
        }
    };
    if next == "fulfilled" && (delivery != "collection" || fulfillment_held(&mut tx, id).await?) {
        return Err(Error(
            StatusCode::CONFLICT,
            "Review the delivery or refund status before fulfillment",
        ));
    }
    if next == "fulfilled"
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM manufacturing_line_progress p
         JOIN commerce_order_lines l ON l.id=p.order_line_id
         WHERE l.order_id=$1 AND p.completed_quantity<p.ordered_quantity)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Complete all manufacturing allocations before fulfilling this order",
        ));
    }
    set_status(&mut tx, id, next, Some(actor)).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn reconcile_delivery(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    actor: Uuid,
) -> Result<()> {
    if fulfillment_held(tx, order).await? {
        return Ok(());
    }
    let fulfilled: bool = sqlx::query_scalar(
        "SELECT o.status='paid' AND o.delivery_method='shipping' AND NOT EXISTS(
            SELECT 1 FROM commerce_order_lines l
            LEFT JOIN manufacturing_line_progress p ON p.order_line_id=l.id
            WHERE l.order_id=o.id AND l.origin<>'studio_digital' AND NOT (
                coalesce(p.directly_delivered_quantity=p.ordered_quantity,false)
                OR (retail.delivered AND (p.order_line_id IS NULL OR (
                    p.completed_quantity=p.ordered_quantity
                    AND p.directly_delivered_quantity=p.direct_allocated_quantity)))
            )
        ) FROM commerce_orders o
        CROSS JOIN LATERAL (SELECT EXISTS(
            SELECT 1 FROM commerce_shipments s WHERE s.order_id=o.id AND s.status='delivered'
        ) AS delivered) retail WHERE o.id=$1",
    )
    .bind(order)
    .fetch_one(&mut **tx)
    .await?;
    if fulfilled {
        set_status(tx, order, "fulfilled", Some(actor)).await?;
    }
    Ok(())
}

pub(super) async fn fulfillment_held(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM commerce_fulfillment_holds WHERE order_id=$1)",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn set_status(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    status: &str,
    actor: Option<Uuid>,
) -> Result<()> {
    if matches!(status, "cancelled" | "expired") {
        restore(tx, id).await?;
    }
    if status == "paid" {
        studio::credit_sales::account_paid_order(tx, id).await?;
        studio::digital_sales::account_paid_order(tx, id).await?;
        promotions::paid(tx, id).await?;
        payments::tax_ledger::queue_sale(tx, id).await?;
    }
    sqlx::query("UPDATE commerce_orders SET status = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(&mut **tx)
        .await?;
    let event = match status {
        "paid" => Some("order_paid"),
        "fulfilled" => Some("order_fulfilled"),
        _ => None,
    };
    if let Some(event) = event {
        notifications::for_order(tx, id, event, format!("{event}:{id}"), status).await?;
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id, event, details)
         VALUES ($1, 'commerce.order.status',
                 jsonb_build_object('order', $2::uuid, 'status', $3::text))",
    )
    .bind(actor)
    .bind(id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn cancel(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (user, _, _) = customer(&db, &h).await?;
    transition(&db, id, Action::Cancel, user, Some(user)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn cancel_unstarted_stripe(db: &PgPool, id: Uuid, user: Uuid) -> Result<bool> {
    let mut tx = db.begin().await?;
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM commerce_orders
         WHERE id=$1 AND user_id=$2 AND payment_method='stripe' FOR UPDATE",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if status.as_deref() == Some("cancelled") {
        return Ok(true);
    }
    if status.as_deref() != Some("awaiting_payment") {
        return Ok(false);
    }
    let attempted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM commerce_payables WHERE order_id=$1)",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if attempted {
        return Ok(false);
    }
    set_status(&mut tx, id, "cancelled", Some(user)).await?;
    tx.commit().await?;
    Ok(true)
}

async fn staff_transition(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(action): Json<Action>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "orders.manage").await?;
    if matches!(action, Action::ConfirmPayment) {
        staff::permission(&db, &h, "payments.confirm").await?;
    }
    transition(&db, id, action, actor, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn expire_one(db: &PgPool) -> Result<bool> {
    let mut tx = db.begin().await?;
    let next: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM commerce_orders WHERE status = 'awaiting_payment' AND expires_at <= now()
           AND (
               payment_method IN ('cash_on_collection','bank_transfer')
               OR (payment_method='stripe' AND NOT EXISTS (
                   SELECT 1 FROM commerce_payables p WHERE p.order_id=commerce_orders.id
               ))
           )
           AND NOT EXISTS (SELECT 1 FROM commerce_manual_payment_totals t WHERE t.order_id=commerce_orders.id)
         ORDER BY expires_at, id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = next else { return Ok(false) };
    if payments::manual::received(&mut tx, id).await? > 0 {
        return Ok(true);
    }
    set_status(&mut tx, id, "expired", None).await?;
    tx.commit().await?;
    Ok(true)
}

pub(crate) async fn worker(db: PgPool) {
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        if payments::evidence::purge(&db).await.is_err() {
            eprintln!("Payment evidence photograph cleanup failed");
        }
        if delivery::clear_expired_checks(&db).await.is_err() {
            eprintln!("Expired delivery tax verification cleanup failed");
        }
        if payments::tax_ledger::process_due(&db).await.is_err() {
            eprintln!("Stripe Tax queue processing failed");
        }
        if payments::reconcile_due(&db).await.is_err() {
            eprintln!("Stripe payment reconciliation failed");
        }
        for _ in 0..50 {
            match expire_one(&db).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    eprintln!("Collection order expiration failed: {error:?}");
                    break;
                }
            }
        }
    }
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/orders", get(customer_list))
        .route("/api/orders/{id}", get(customer_detail))
        .route("/api/orders/{id}/cancel", post(cancel))
        .route("/api/admin/orders", get(staff_list))
        .route(
            "/api/admin/orders/{id}",
            get(staff_detail).post(staff_transition),
        )
}

use super::*;

#[derive(Deserialize)]
struct Request {
    id: Uuid,
    amount_cents: i64,
    reason: String,
}

#[derive(Deserialize)]
struct Decision {
    approved_cents: Option<i64>,
    note: String,
}

const UNAVAILABLE: Error = Error(
    StatusCode::CONFLICT,
    "Review the refund request and remaining refundable balance",
);

async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(input): Json<Request>,
) -> Result<StatusCode> {
    origin(&h)?;
    let owner = customer(&db, &h).await?.0;
    let reason = addresses::clean(&input.reason, 500, false)?;
    let mut tx = db.begin().await?;
    let o = locked_order(&mut tx, order, Some(owner)).await?;
    let prior: Option<bool>=sqlx::query_scalar(
        "SELECT order_id=$2 AND requested_cents=$3 AND reason=$4 FROM commerce_refund_requests WHERE id=$1",
    ).bind(input.id).bind(order).bind(input.amount_cents).bind(&reason).fetch_optional(&mut *tx).await?;
    if let Some(same) = prior {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(UNAVAILABLE)
        };
    }
    if !matches!(o.status.as_str(), "paid" | "fulfilled")
        || input.amount_cents <= 0
        || input.amount_cents > refunds::refundable_balance(&mut tx, order, o.total_cents).await?
    {
        return Err(UNAVAILABLE);
    }
    let saved=sqlx::query(
        "INSERT INTO commerce_refund_requests(id,order_id,requested_cents,reason)
         SELECT $1,$2,$3,$4 WHERE (SELECT count(*) FROM commerce_refund_requests WHERE order_id=$2)<10
           AND NOT EXISTS (SELECT 1 FROM commerce_refund_requests r
             LEFT JOIN commerce_refund_request_decisions d ON d.request_id=r.id
             LEFT JOIN commerce_refunds f ON f.request_id=r.id
             WHERE r.order_id=$2 AND (d.request_id IS NULL OR (d.approved_cents IS NOT NULL AND f.id IS NULL)))
         ON CONFLICT DO NOTHING",
    ).bind(input.id).bind(order).bind(input.amount_cents).bind(reason).execute(&mut *tx).await?;
    if saved.rows_affected() != 1 {
        return Err(UNAVAILABLE);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decide(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, request)): Path<(Uuid, Uuid)>,
    Json(input): Json<Decision>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.refund").await?;
    let note = addresses::clean(&input.note, 500, false)?;
    let mut tx = db.begin().await?;
    let o = locked_order(&mut tx, order, None).await?;
    let row: (i64,Option<bool>)=sqlx::query_as(
        "SELECT r.requested_cents,CASE WHEN d.request_id IS NOT NULL THEN d.actor=$3 AND d.approved_cents IS NOT DISTINCT FROM $4 AND d.note=$5 END
         FROM commerce_refund_requests r LEFT JOIN commerce_refund_request_decisions d ON d.request_id=r.id
         WHERE r.id=$1 AND r.order_id=$2",
    ).bind(request).bind(order).bind(actor).bind(input.approved_cents).bind(&note).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if let Some(same) = row.1 {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(UNAVAILABLE)
        };
    }
    let balance = refunds::refundable_balance(&mut tx, order, o.total_cents).await?;
    if input
        .approved_cents
        .is_some_and(|amount| amount <= 0 || amount > row.0 || amount > balance)
    {
        return Err(UNAVAILABLE);
    }
    sqlx::query("INSERT INTO commerce_refund_request_decisions(request_id,actor,approved_cents,note) VALUES($1,$2,$3,$4)")
        .bind(request).bind(actor).bind(input.approved_cents).bind(note).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(db: &PgPool, order: Uuid, owner: Option<Uuid>) -> Result<Response> {
    let raw: Option<String>=sqlx::query_scalar(
        "SELECT coalesce((SELECT jsonb_agg(jsonb_build_object('id',r.id,'requested_cents',r.requested_cents,'reason',r.reason,
         'requested_at',r.requested_at,'approved_cents',d.approved_cents,'decided_at',d.decided_at,'note',d.note,
         'refund_status',f.status) ORDER BY r.requested_at DESC,r.id)
         FROM commerce_refund_requests r LEFT JOIN commerce_refund_request_decisions d ON d.request_id=r.id
         LEFT JOIN commerce_refunds f ON f.request_id=r.id WHERE r.order_id=o.id),'[]')::text
         FROM commerce_orders o WHERE o.id=$1 AND ($2::uuid IS NULL OR o.user_id=$2)",
    ).bind(order).bind(owner).fetch_optional(db).await?;
    Ok(private(
        serde_json::from_str(&raw.ok_or(MISSING)?).map_err(|_| bad())?,
    ))
}

async fn customer_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    list(&db, order, Some(customer(&db, &h).await?.0)).await
}

async fn staff_list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "payments.refund").await?;
    list(&db, order, None).await
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/orders/{order}/refund-requests",
            get(customer_list).post(submit),
        )
        .route("/api/admin/orders/{order}/refund-requests", get(staff_list))
        .route(
            "/api/admin/orders/{order}/refund-requests/{request}",
            post(decide),
        )
}

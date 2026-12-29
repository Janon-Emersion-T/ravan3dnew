use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Deserialize)]
struct Claim {
    id: Uuid,
    reference: String,
    photograph: Option<String>,
}

async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(input): Json<Claim>,
) -> Result<StatusCode> {
    origin(&h)?;
    let customer = customer(&db, &h).await?.0;
    let reference = addresses::clean(&input.reference, 120, false)?;
    let mut tx = db.begin().await?;
    let current = locked_order(&mut tx, order, Some(customer)).await?;
    if current.status != "awaiting_payment" || current.payment_method != "bank_transfer" {
        return Err(Error(
            StatusCode::CONFLICT,
            "This order is not awaiting a bank transfer",
        ));
    }
    let photograph = if let Some(encoded) = input.photograph {
        let bytes = STANDARD.decode(encoded).map_err(|_| bad())?;
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
            return Err(bad());
        }
        Some(
            tokio::task::spawn_blocking(move || {
                manufacturing::quality::normalize_photo(&Bytes::from(bytes))
            })
            .await
            .map_err(|_| bad())??,
        )
    } else {
        None
    };

    let prior: Option<bool> = sqlx::query_scalar(
        "SELECT order_id=$2 AND reference=$3 AND photograph IS NOT DISTINCT FROM $4
         FROM commerce_payment_evidence WHERE id=$1",
    )
    .bind(input.id)
    .bind(order)
    .bind(&reference)
    .bind(&photograph)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = prior {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }

    let saved = sqlx::query(
        "INSERT INTO commerce_payment_evidence(id,order_id,reference,photograph)
         SELECT $1,$2,$3,$4 WHERE (SELECT count(*) FROM commerce_payment_evidence WHERE order_id=$2)<8
         ON CONFLICT DO NOTHING",
    )
    .bind(input.id)
    .bind(order)
    .bind(reference)
    .bind(photograph)
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "This reference already exists or the evidence limit was reached",
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reviewer(db: &PgPool, h: &HeaderMap) -> Result<()> {
    staff::permission(db, h, "orders.manage").await?;
    staff::permission(db, h, "payments.confirm").await?;
    Ok(())
}

async fn list(db: &PgPool, order: Uuid, owner: Option<Uuid>) -> Result<Response> {
    let data: Option<String> = sqlx::query_scalar(
        "SELECT coalesce((SELECT jsonb_agg(jsonb_build_object('id',e.id,'reference',e.reference,
            'submitted_at',e.submitted_at,'has_photograph',e.photograph IS NOT NULL)
            ORDER BY e.submitted_at,e.id) FROM commerce_payment_evidence e WHERE e.order_id=o.id),'[]')::text
         FROM commerce_orders o WHERE o.id=$1 AND ($2::uuid IS NULL OR o.user_id=$2)",
    ).bind(order).bind(owner).fetch_optional(db).await?;
    Ok(private(
        serde_json::from_str(&data.ok_or(MISSING)?).map_err(|_| bad())?,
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
    reviewer(&db, &h).await?;
    list(&db, order, None).await
}

async fn download(db: &PgPool, order: Uuid, id: Uuid, owner: Option<Uuid>) -> Result<Response> {
    let bytes: Vec<u8> = sqlx::query_scalar(
        "SELECT e.photograph FROM commerce_payment_evidence e JOIN commerce_orders o ON o.id=e.order_id
         WHERE e.id=$1 AND o.id=$2 AND e.photograph IS NOT NULL AND ($3::uuid IS NULL OR o.user_id=$3)",
    ).bind(id).bind(order).bind(owner).fetch_optional(db).await?.ok_or(MISSING)?;
    Ok((
        [
            ("content-type", "image/jpeg"),
            (
                "content-disposition",
                "attachment; filename=payment-evidence.jpg",
            ),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

async fn customer_download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    download(&db, order, id, Some(customer(&db, &h).await?.0)).await
}

async fn staff_download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    reviewer(&db, &h).await?;
    download(&db, order, id, None).await
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/orders/{order}/payment-evidence",
            get(customer_list)
                .post(submit)
                .layer(DefaultBodyLimit::max(3 * 1024 * 1024)),
        )
        .route(
            "/api/orders/{order}/payment-evidence/{id}",
            get(customer_download),
        )
        .route(
            "/api/admin/orders/{order}/payment-evidence",
            get(staff_list),
        )
        .route(
            "/api/admin/orders/{order}/payment-evidence/{id}",
            get(staff_download),
        )
}

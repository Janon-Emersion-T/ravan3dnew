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
            'submitted_at',e.submitted_at,'has_photograph',e.photograph IS NOT NULL AND NOT payment_evidence_photo_due(e.order_id,e.submitted_at))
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
         WHERE e.id=$1 AND o.id=$2 AND e.photograph IS NOT NULL AND NOT payment_evidence_photo_due(e.order_id,e.submitted_at) AND ($3::uuid IS NULL OR o.user_id=$3)",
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

#[derive(Deserialize)]
struct Retention {
    days: Option<i32>,
}

async fn retention(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "payments.configure").await?;
    let days: Option<i32> =
        sqlx::query_scalar("SELECT evidence_photo_retention_days FROM payment_settings")
            .fetch_one(&db)
            .await?;
    Ok(private(json!({"days":days})))
}

async fn save_retention(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Retention>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.configure").await?;
    if input.days.is_some_and(|days| !(1..=3650).contains(&days)) {
        return Err(bad());
    }
    sqlx::query(
        "WITH updated AS (UPDATE payment_settings SET evidence_photo_retention_days=$2 RETURNING evidence_photo_retention_days)
         INSERT INTO auth_audit_logs(user_id,event,details)
         SELECT $1,'commerce.payment_evidence.retention',jsonb_build_object('days',evidence_photo_retention_days) FROM updated",
    ).bind(actor).bind(input.days).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::auth) async fn purge(db: &PgPool) -> Result<()> {
    let mut tx = db.begin().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT e.id FROM commerce_payment_evidence e JOIN commerce_orders o ON o.id=e.order_id
         WHERE e.photograph IS NOT NULL AND payment_evidence_photo_due(e.order_id,e.submitted_at)
         ORDER BY e.submitted_at,e.id LIMIT 50 FOR UPDATE OF o SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE commerce_payment_evidence e SET photograph=NULL,photograph_purged_at=now()
         WHERE e.id=ANY($1) AND e.photograph IS NOT NULL AND payment_evidence_photo_due(e.order_id,e.submitted_at)",
    ).bind(ids).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/payment-evidence-retention",
            get(retention).post(save_retention),
        )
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

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn evidence_retention_preserves_open_refund_and_reference(db: PgPool) {
    let user = Uuid::new_v4();
    let order = Uuid::new_v4();
    let claim = Uuid::new_v4();
    let request = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,'evidence@example.test','fixture','Fixture')")
        .bind(user).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,status,payment_method,delivery_method,currency,
        subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,delivery_snapshot,expires_at,updated_at)
        VALUES($1,$2,$1,'fulfilled','bank_transfer','shipping','CAD',100,0,100,1,0,'Fixture','','{}',
          now()-interval '3 days',now()-interval '3 days')")
        .bind(order).bind(user).execute(&db).await.unwrap();
    sqlx::query(
        "INSERT INTO commerce_payment_evidence(id,order_id,reference,photograph,submitted_at)
        VALUES($1,$2,'Fixture claim',decode('ffd8','hex'),now()-interval '3 days')",
    )
    .bind(claim)
    .bind(order)
    .execute(&db)
    .await
    .unwrap();
    purge(&db).await.unwrap();
    assert!(download(&db, order, claim, Some(user)).await.is_ok());
    assert!(matches!(
        download(&db, order, claim, Some(Uuid::new_v4())).await,
        Err(Error(StatusCode::NOT_FOUND, _))
    ));
    sqlx::query("UPDATE payment_settings SET evidence_photo_retention_days=1")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO commerce_refund_requests(id,order_id,requested_cents,reason) VALUES($1,$2,100,'Fixture hold')")
        .bind(request).bind(order).execute(&db).await.unwrap();
    purge(&db).await.unwrap();
    assert!(download(&db, order, claim, Some(user)).await.is_ok());
    sqlx::query("INSERT INTO commerce_refund_request_decisions(request_id,actor,note) VALUES($1,$2,'Declined')")
        .bind(request).bind(user).execute(&db).await.unwrap();
    assert!(matches!(
        download(&db, order, claim, Some(user)).await,
        Err(Error(StatusCode::NOT_FOUND, _))
    ));
    purge(&db).await.unwrap();
    purge(&db).await.unwrap();
    let record: (String, bool, bool) = sqlx::query_as(
        "SELECT reference,photograph IS NULL,photograph_purged_at IS NOT NULL
         FROM commerce_payment_evidence WHERE id=$1",
    )
    .bind(claim)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(record, ("Fixture claim".to_owned(), true, true));
}

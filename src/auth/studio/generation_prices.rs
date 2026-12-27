use super::*;

pub(super) async fn units(tx: &mut Tx<'_>, user: Uuid, operation: &str) -> Result<i32> {
    sqlx::query_scalar(
        "SELECT credit_units FROM studio_generation_prices WHERE operation=$1
      AND (user_id IS NULL OR user_id=$2) ORDER BY (user_id IS NOT NULL) DESC LIMIT 1",
    )
    .bind(operation)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(UNAVAILABLE)
}

pub(super) async fn preview(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    membership::ensure_monthly_credit(&mut tx, user).await?;
    let (free, granted) = cost::allowance(&mut tx, user).await?;
    let mut prices = json!({});
    for operation in ["text", "image", "multiview", "regeneration"] {
        prices[operation] = json!(units(&mut tx, user, operation).await?);
    }
    tx.commit().await?;
    Ok(private(
        json!({"free":free,"granted":granted,"prices":prices}),
    ))
}

#[derive(Deserialize)]
struct Pricing {
    user_id: Option<Uuid>,
    operation: String,
    credit_units: Option<i32>,
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Pricing>,
) -> Result<StatusCode> {
    origin(&h)?;
    let permission = if input.user_id.is_some() {
        "studio.allowances"
    } else {
        "studio.configure"
    };
    let actor = staff::permission(&db, &h, permission).await?;
    if !matches!(
        input.operation.as_str(),
        "text" | "image" | "multiview" | "regeneration"
    ) || input.credit_units.is_some_and(|n| !(1..=100).contains(&n))
        || (input.user_id.is_none() && input.credit_units.is_none())
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    if let Some(units) = input.credit_units {
        sqlx::query(
            "INSERT INTO studio_generation_prices(user_id,operation,credit_units) VALUES($1,$2,$3)
             ON CONFLICT(user_id,operation) DO UPDATE SET credit_units=excluded.credit_units",
        )
        .bind(input.user_id)
        .bind(&input.operation)
        .bind(units)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM studio_generation_prices WHERE user_id=$1 AND operation=$2")
            .bind(input.user_id)
            .bind(&input.operation)
            .execute(&mut *tx)
            .await?;
    }
    audit(&mut tx,actor,"studio.generation.pricing",json!({"customer":input.user_id,"operation":input.operation,"credit_units":input.credit_units})).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Scope {
    user: Option<Uuid>,
}

async fn inspect(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Query(scope): axum::extract::Query<Scope>,
) -> Result<Response> {
    staff::permission(
        &db,
        &h,
        if scope.user.is_some() {
            "studio.allowances"
        } else {
            "studio.configure"
        },
    )
    .await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_object_agg(operation,credit_units),'{}')::text
        FROM studio_generation_prices WHERE user_id IS NOT DISTINCT FROM $1::uuid",
    )
    .bind(scope.user)
    .fetch_one(&db)
    .await?;
    Ok(private(parse(&raw)?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/generation-prices", get(preview))
        .route(
            "/api/admin/studio/generation-prices",
            get(inspect).post(save),
        )
}

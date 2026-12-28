use super::*;
use axum::extract::Path;
use serde::Serialize;

#[derive(sqlx::FromRow, Serialize)]
pub(super) struct Balance {
    included: i32,
    revision_unit_cents: Option<i64>,
    used: i64,
    adjustments: i64,
    purchased: i64,
    remaining: i64,
}

pub(super) async fn balance<'a>(db: impl sqlx::PgExecutor<'a>, request: Uuid) -> Result<Balance> {
    sqlx::query_as(
        "SELECT *,greatest(included+adjustments+purchased-used,0) AS remaining
         FROM studio_revision_balances WHERE id=$1",
    )
    .bind(request)
    .fetch_one(db)
    .await
    .map_err(Into::into)
}

pub(super) async fn overview(db: &PgPool, request: Uuid) -> Result<Value> {
    let balance = balance(db, request).await?;
    let extras: Value = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(t ORDER BY t.created_at DESC),'[]') FROM (
         SELECT q.id,q.extra_revision_units AS units,q.amount_cents,q.note,q.created_at,q.expires_at,d.decision
         FROM studio_quotes q LEFT JOIN studio_quote_decisions d ON d.quote_id=q.id
         WHERE q.request_id=$1 AND q.extra_revision_units IS NOT NULL ORDER BY q.created_at DESC LIMIT 50) t",
    ).bind(request).fetch_one(db).await?;
    Ok(json!({"balance":balance,"additional_quotes":extras}))
}

pub(super) async fn require_slot(tx: &mut Tx<'_>, request: Uuid, number: i32) -> Result<()> {
    if number > 1 && balance(&mut **tx, request).await?.remaining == 0 {
        return Err(Error(
            StatusCode::CONFLICT,
            "No revisions remain. Ask Studio staff to adjust the allowance or quote additional revisions.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerAllowance {
    included: Option<i32>,
    reason: String,
}

async fn customer_allowance(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
    Json(input): Json<CustomerAllowance>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.allowances").await?;
    let reason = addresses::clean(&input.reason, 1200, false)?;
    let mut tx = db.begin().await?;
    if let Some(units) = input.included {
        if !(0..=99).contains(&units) {
            return Err(bad());
        }
        let n=sqlx::query("INSERT INTO studio_customer_revision_policies(user_id,included_revisions)
            SELECT id,$2 FROM users WHERE id=$1 ON CONFLICT(user_id) DO UPDATE SET included_revisions=excluded.included_revisions")
            .bind(user).bind(units).execute(&mut *tx).await?.rows_affected();
        if n == 0 {
            return Err(MISSING);
        }
    } else {
        sqlx::query("DELETE FROM studio_customer_revision_policies WHERE user_id=$1")
            .bind(user)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        actor,
        "studio.design.customer_revision_policy",
        json!({"customer":user,"included":input.included,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Adjustment {
    units: Option<i32>,
    unit_cents: Option<i64>,
    reason: String,
}

async fn adjust(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<Adjustment>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.allowances").await?;
    let reason = addresses::clean(&input.reason, 1200, false)?;
    let units = input.units.unwrap_or(0);
    if !(-49..=49).contains(&units)
        || input
            .unit_cents
            .is_some_and(|rate| !(0..=100_000_000).contains(&rate))
        || (units == 0 && input.unit_cents.is_none())
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    lock(&mut tx, request, None).await?;
    let current = balance(&mut *tx, request).await?;
    let id = Uuid::new_v4();
    if units != 0 {
        let total = i64::from(current.included) + current.adjustments + i64::from(units);
        if !(0..=99).contains(&total) || total + current.purchased < current.used {
            return Err(CHANGED);
        }
        sqlx::query("INSERT INTO studio_revision_allowance_adjustments(id,request_id,actor,units,reason) VALUES($1,$2,$3,$4,$5)")
            .bind(id).bind(request).bind(actor).bind(units).bind(&reason).execute(&mut *tx).await?;
    }
    if let Some(rate) = input.unit_cents {
        sqlx::query("UPDATE studio_service_requests SET revision_unit_cents=$2 WHERE id=$1")
            .bind(request)
            .bind(rate)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        actor,
        "studio.design.revision_adjustment",
        json!({"request":request,"adjustment":id,"units":units,"previous_unit_cents":current.revision_unit_cents,"unit_cents":input.unit_cents,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn lock(
    tx: &mut Tx<'_>,
    request: Uuid,
    customer: Option<Uuid>,
) -> Result<(Uuid, Uuid, String)> {
    sqlx::query_as(
        "SELECT p.id,p.user_id,p.title FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         WHERE r.id=$1 AND r.kind='professional' AND r.state<>'declined' AND p.state='draft'
         AND ($2::uuid IS NULL OR p.user_id=$2)
         AND NOT EXISTS (SELECT 1 FROM studio_design_completions WHERE request_id=r.id)
         FOR UPDATE OF r,p",
    ).bind(request).bind(customer).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdditionalQuote {
    units: i32,
    days: i32,
    note: String,
}

async fn quote(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
    Json(input): Json<AdditionalQuote>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    let note = addresses::clean(&input.note, 1200, false)?;
    if !(1..=49).contains(&input.units) || !(1..=365).contains(&input.days) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let (project, user, title) = lock(&mut tx, request, None).await?;
    let current = balance(&mut *tx, request).await?;
    let rate = current.revision_unit_cents.ok_or(CHANGED)?;
    let amount = rate * i64::from(input.units);
    if !(1..=100_000_000).contains(&amount)
        || current.used + current.remaining + i64::from(input.units) > 49
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Additional revisions require a positive configured rate and room within the revision limit.",
        ));
    }
    let pending:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM studio_quotes q LEFT JOIN studio_quote_decisions d ON d.quote_id=q.id
         WHERE q.request_id=$1 AND q.extra_revision_units IS NOT NULL AND q.expires_at>now()
         AND (d.decision IS NULL OR (d.decision='accepted' AND NOT EXISTS (
           SELECT 1 FROM commerce_orders o WHERE o.studio_quote_id=q.id AND o.status='paid'
         ))))",
    ).bind(request).fetch_one(&mut *tx).await?;
    if pending {
        return Err(Error(
            StatusCode::CONFLICT,
            "Resolve the existing additional revision quotation first.",
        ));
    }
    let id = Uuid::new_v4();
    let snapshot = json!({"title":format!("{title} ? additional design revisions"),"project":project,
        "kind":"professional","currency":"CAD","amount_cents":amount,
        "fees":{"revision_cents":rate,"revisions":input.units,"revision_total_cents":amount}});
    sqlx::query("INSERT INTO studio_quotes(id,request_id,actor,snapshot,amount_cents,note,expires_at,extra_revision_units,price_floor_cents)
        VALUES($1,$2,$3,$4,$5,$6,now()+make_interval(days=>$7),$8,$5)")
        .bind(id).bind(request).bind(actor).bind(snapshot).bind(amount).bind(note).bind(input.days).bind(input.units)
        .execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.design.additional_revision_quote",
        json!({"request":request,"quote":id,"units":input.units,"amount_cents":amount}),
    )
    .await?;
    notify(
        &mut tx,
        user,
        project,
        "quotation",
        &format!("quote:{id}"),
        "An additional revision quotation is available.",
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    decision: String,
}

async fn decide(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((request, quote)): Path<(Uuid, Uuid)>,
    Json(input): Json<Decision>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !matches!(input.decision.as_str(), "accepted" | "declined" | "changes") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    lock(&mut tx, request, Some(user)).await?;
    let inserted = sqlx::query(
        "INSERT INTO studio_quote_decisions(quote_id,decision) SELECT id,$3 FROM studio_quotes
         WHERE id=$1 AND request_id=$2 AND extra_revision_units IS NOT NULL AND expires_at>now()
         ON CONFLICT(quote_id) DO NOTHING",
    )
    .bind(quote)
    .bind(request)
    .bind(&input.decision)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted != 1 {
        return Err(CHANGED);
    }
    audit(
        &mut tx,
        user,
        "studio.design.additional_revision_decision",
        json!({"request":request,"quote":quote,"decision":input.decision}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/studio/customers/{id}/revision-policy",
            post(customer_allowance),
        )
        .route(
            "/api/admin/studio/services/{id}/revision-adjustments",
            post(adjust),
        )
        .route(
            "/api/admin/studio/services/{id}/revision-quotes",
            post(quote),
        )
        .route(
            "/api/studio/services/{id}/revision-quotes/{quote}/decision",
            post(decide),
        )
}

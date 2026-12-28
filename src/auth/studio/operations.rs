use super::*;
use axum::{
    extract::{ConnectInfo, Path, Request},
    middleware::Next,
};
use std::net::SocketAddr;

pub(super) async fn rate_limit(
    State(db): State<PgPool>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(peer) = peer else {
        return next.run(request).await;
    };
    let category = match request.uri().path().rsplit('/').next() {
        Some("conversation") => "conversation",
        Some("generate") => "generation",
        Some("files") if request.method() == axum::http::Method::PUT => "upload",
        Some("logo-contours" | "personalize-contours") => "contours",
        _ => return next.run(request).await,
    };
    if request.method() == axum::http::Method::GET {
        return next.run(request).await;
    }
    let maximum = match category {
        "upload" | "contours" => 30,
        "generation" => 25,
        _ => 40,
    };
    let fingerprint = digest(&peer.0.0.ip().to_string());
    let count=sqlx::query_scalar::<_,i32>(
        "INSERT INTO studio_request_limits(source_digest,bucket,category)
         VALUES($1,date_bin('5 minutes',now(),timestamptz '2020-01-01 00:00:00+00'),$2)
         ON CONFLICT(source_digest,bucket,category) DO UPDATE SET requests=studio_request_limits.requests+1
         RETURNING requests",
    ).bind(fingerprint).bind(category).fetch_one(&db).await;
    match count {
        Ok(count) if count <= maximum => next.run(request).await,
        Ok(_) => Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many Studio requests from this connection",
        )
        .into_response(),
        Err(error) => Error::from(error).into_response(),
    }
}

pub(super) async fn alert(
    tx: &mut Tx<'_>,
    key: &str,
    category: &str,
    body: &str,
    project: Option<Uuid>,
) -> Result<()> {
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO studio_operational_alerts(id,event_key,category,body,project_id)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT(event_key) DO NOTHING",
    )
    .bind(id)
    .bind(key)
    .bind(category)
    .bind(body)
    .bind(project)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 1 {
        sqlx::query(
            "INSERT INTO email_outbox(id,recipient,subject,body)
             SELECT $1,admin_email,'Ravan3D Studio operational alert',$2 FROM studio_settings
             WHERE admin_email IS NOT NULL",
        )
        .bind(id)
        .bind(body)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub(super) async fn refusal(db: &PgPool, user: Uuid, project: Uuid, error: &Error) -> Result<()> {
    let day = chrono::Utc::now().date_naive();
    if error.0 == StatusCode::PAYMENT_REQUIRED {
        let mut tx = db.begin().await?;
        notify(
            &mut tx,
            user,
            project,
            "allowance_exhausted",
            &format!("allowance:{day}"),
            error.1,
        )
        .await?;
        tx.commit().await?;
    } else if error.1 == "The provider budget currently prevents this request" {
        let mut tx = db.begin().await?;
        alert(
            &mut tx,
            &format!("budget:{day}:{user}"),
            "budget",
            "A Studio generation was blocked by configured provider spending limits.",
            Some(project),
        )
        .await?;
        tx.commit().await?;
    }
    Ok(())
}

pub(super) async fn maintenance(db: &PgPool) -> Result<()> {
    sqlx::query("DELETE FROM studio_request_limits WHERE bucket<now()-interval '1 day'")
        .execute(db)
        .await?;
    // Erase retired credentials only after all queued or unresolved operations using that key have settled.
    sqlx::query(
        "UPDATE studio_credentials c SET sealed=''::bytea
         WHERE octet_length(c.sealed)>0 AND NOT EXISTS(SELECT 1 FROM studio_providers p
                WHERE p.name=c.provider AND p.credential_version=c.version)
           AND NOT EXISTS(SELECT 1 FROM studio_usage u WHERE u.provider=c.provider
                AND u.credential_version=c.version AND u.status IN ('reserved','uncertain'))",
    )
    .execute(db)
    .await?;
    let mut tx = db.begin().await?;
    let quotes:Vec<(Uuid,Uuid,Uuid)>=sqlx::query_as(
        "SELECT q.id,p.id,p.user_id FROM studio_service_requests r
         JOIN studio_projects p ON p.id=r.project_id
         JOIN LATERAL(SELECT id,expires_at FROM studio_quotes WHERE request_id=r.id AND extra_revision_units IS NULL ORDER BY created_at DESC LIMIT 1) q ON true
         WHERE r.state='quoted' AND q.expires_at BETWEEN now() AND now()+interval '24 hours'
           AND NOT EXISTS(SELECT 1 FROM studio_notifications n WHERE n.user_id=p.user_id AND n.event_key='quote-expiry:'||q.id)
         ORDER BY q.expires_at LIMIT 25",
    ).fetch_all(&mut *tx).await?;
    for (quote, project, user) in quotes {
        notify(
            &mut tx,
            user,
            project,
            "quote_expiring",
            &format!("quote-expiry:{quote}"),
            "A quotation in Creation Studio expires within 24 hours.",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn alerts(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.finance").await?;
    let raw:String=sqlx::query_scalar(
        "SELECT coalesce(json_agg(a),'[]')::text FROM (SELECT id,category,body,project_id,created_at,acknowledged_at
             FROM studio_operational_alerts ORDER BY (acknowledged_at IS NOT NULL),created_at DESC LIMIT 75) a",
    ).fetch_one(&db).await?;
    Ok(private(parse(&raw)?))
}
async fn acknowledge(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.finance").await?;
    sqlx::query(
        "UPDATE studio_operational_alerts SET acknowledged_by=$2,acknowledged_at=now()
                WHERE id=$1 AND acknowledged_at IS NULL",
    )
    .bind(id)
    .bind(actor)
    .execute(&db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Settlement {
    accounted_micros: i64,
    reason: String,
}
async fn settle(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Settlement>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.finance").await?;
    let reason = clean(&input.reason, 1000, false)?;
    if !(0..=100_000_000_000).contains(&input.accounted_micros) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let changed=sqlx::query(
        "UPDATE studio_usage SET status='accounted',accounted_micros=$2,settled_at=now() WHERE id=$1 AND status='uncertain'
         AND NOT EXISTS(SELECT 1 FROM studio_jobs WHERE usage_id=$1 AND status='reconcile')",
    ).bind(id).bind(input.accounted_micros).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    audit(
        &mut tx,
        actor,
        "studio.finance.reconcile",
        json!({"usage":id,"accounted_micros":input.accounted_micros,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RestoreCredit {
    reason: String,
}
async fn restore_credit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<RestoreCredit>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.finance").await?;
    let reason = clean(&input.reason, 1000, false)?;
    let mut tx = db.begin().await?;
    let changed = sqlx::query(
        "UPDATE studio_jobs SET credit_state='released',updated_at=now()
              WHERE id=$1 AND status='failed' AND credit_state='spent'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    sqlx::query("INSERT INTO studio_credit_events(job_id,action,actor,reason) VALUES($1,'release',$2,$3) ON CONFLICT DO NOTHING")
        .bind(id).bind(actor).bind(reason).execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.credit.restore",
        json!({"job":id,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, serde::Serialize)]
struct Preferences {
    completion_email: bool,
    failure_email: bool,
}

async fn preferences(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let (completion_email, failure_email) = sqlx::query_as(
        "SELECT completion_email,failure_email FROM studio_customer_preferences WHERE user_id=$1",
    )
    .bind(user)
    .fetch_optional(&db)
    .await?
    .unwrap_or((true, true));
    Ok(private(json!(Preferences {
        completion_email,
        failure_email
    })))
}
async fn save_preferences(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Preferences>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    sqlx::query(
        "INSERT INTO studio_customer_preferences(user_id,completion_email,failure_email) VALUES($1,$2,$3)
         ON CONFLICT(user_id) DO UPDATE SET completion_email=EXCLUDED.completion_email,
              failure_email=EXCLUDED.failure_email,updated_at=now()",
    ).bind(user).bind(input.completion_email).bind(input.failure_email).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn restricted_terms(
    tx: &mut Tx<'_>,
    project: Uuid,
    stage: &str,
    text: &str,
) -> Result<bool> {
    let words: String = sqlx::query_scalar("SELECT additional_safety_terms FROM studio_settings")
        .fetch_one(&mut **tx)
        .await?;
    let lowered = text.to_lowercase();
    let matched = words
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|term| lowered.contains(&term.to_lowercase()));
    if matched {
        sqlx::query(
            "INSERT INTO studio_safety(project_id,stage,outcome) VALUES($1,$2,'additional_policy')",
        )
        .bind(project)
        .bind(stage)
        .execute(&mut **tx)
        .await?;
    }
    Ok(matched)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/studio/preferences",
            get(preferences).post(save_preferences),
        )
        .route("/api/admin/studio/alerts", get(alerts))
        .route(
            "/api/admin/studio/alerts/{id}/acknowledge",
            post(acknowledge),
        )
        .route("/api/admin/studio/usage/{id}/settle", post(settle))
        .route(
            "/api/admin/studio/jobs/{id}/restore-credit",
            post(restore_credit),
        )
}

use super::*;
use axum::extract::Path;

const LIMIT: Error = Error(
    StatusCode::TOO_MANY_REQUESTS,
    "This project's design conversation token limit was reached",
);

pub(super) async fn limit(tx: &mut Tx<'_>, project: Uuid, default: i32) -> Result<i32> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(assistant_token_override,$2) FROM studio_projects WHERE id=$1",
    )
    .bind(project)
    .bind(default)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn reserve(
    db: &PgPool,
    project: Uuid,
    usage: Uuid,
    maximum: i32,
    input: i64,
    output_limit: i32,
) -> Result<i32> {
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let consumed: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(CASE WHEN status='accounted' AND input_tokens IS NOT NULL AND output_tokens IS NOT NULL
            THEN input_tokens+output_tokens ELSE assistant_tokens_reserved END),0)::bigint
         FROM studio_usage WHERE project_id=$1 AND id<>$2 AND operation='conversation'
            AND provider='openai' AND status<>'released'",
    )
    .bind(project).bind(usage).fetch_one(&mut *tx).await?;
    let output = (i64::from(maximum) - consumed - input).min(i64::from(output_limit));
    if output < 128 {
        return Err(LIMIT);
    }
    let reserved = i32::try_from(input + output).map_err(|_| LIMIT)?;
    let updated = sqlx::query(
        "UPDATE studio_usage SET assistant_tokens_reserved=$3 WHERE id=$1 AND project_id=$2
         AND operation='conversation' AND provider='openai' AND status='reserved' AND assistant_tokens_reserved=0",
    ).bind(usage).bind(project).bind(reserved).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(CHANGED);
    }
    tx.commit().await?;
    i32::try_from(output).map_err(|_| LIMIT)
}

#[derive(Deserialize)]
struct Override {
    token_limit: Option<i32>,
    expected_limit: Option<i32>,
}

pub(super) fn valid_limit(limit: i32) -> bool {
    limit == 0 || (128..=10_000_000).contains(&limit)
}

async fn save_override(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(input): Json<Override>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    if input.token_limit.is_some_and(|limit| !valid_limit(limit)) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let updated = sqlx::query(
        "UPDATE studio_projects SET assistant_token_override=$2 WHERE id=$1
         AND assistant_token_override IS NOT DISTINCT FROM $3 AND state<>'deleted'",
    )
    .bind(project)
    .bind(input.token_limit)
    .bind(input.expected_limit)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(CHANGED);
    }
    audit(
        &mut tx,
        actor,
        "studio.assistant_token_limit",
        json!({"project":project,"previous":input.expected_limit,"limit":input.token_limit}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/admin/studio/projects/{project}/assistant-budget",
        post(save_override),
    )
}

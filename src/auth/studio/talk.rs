use super::*;
use axum::extract::Path;

#[derive(Deserialize)]
struct Message {
    id: Uuid,
    text: String,
    #[serde(default)]
    references: Vec<Uuid>,
    revision: i64,
}

async fn converse(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(request): Json<Message>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let text = clean(&request.text, 3600, true)?;
    if request.references.len() > 4
        || (text.is_empty() && request.references.is_empty())
        || request
            .references
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != request.references.len()
    {
        return Err(bad());
    }
    projects::owned(&db, project, user).await?;
    let mut images = Vec::new();
    for id in request.references {
        images.push(files::reference(&db, project, id).await?);
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    cost::permitted(&mut tx, user).await?;
    let p = projects::lock(&mut tx, project, user).await?;
    let existing: Option<(Uuid, Uuid, String)> =
        sqlx::query_as("SELECT user_id,project_id,status FROM studio_usage WHERE id=$1")
            .bind(request.id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((prior_user, prior_project, state)) = existing {
        if prior_user == user && prior_project == project && state == "accounted" {
            return Ok(private(json!({"saved":true})));
        }
        return Err(CHANGED);
    }
    if p.revision != request.revision {
        return Err(CHANGED);
    }
    let available:bool=sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT 1 FROM studio_usage WHERE project_id=$2 AND operation='conversation' AND status='reserved')
          AND conversations_per_day>(SELECT count(*) FROM studio_usage
              WHERE user_id=$1 AND operation='conversation' AND created_at>=date_trunc('day',now(),'UTC'))
          AND (SELECT count(*) FROM studio_usage WHERE operation='conversation' AND status='reserved') < concurrency
         FROM studio_settings",
    ).bind(user).bind(project).fetch_one(&mut *tx).await?;
    if !available {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "The Studio conversation limit was reached. Try again later.",
        ));
    }
    if operations::restricted_terms(
        &mut tx,
        project,
        "conversation",
        &format!("{text} {}", p.specification),
    )
    .await?
    {
        tx.commit().await?;
        return Err(provider::Failure::Blocked.api());
    }
    let (style, mode): (String, String) =
        sqlx::query_as("SELECT instructions,generation_mode FROM studio_settings")
            .fetch_one(&mut *tx)
            .await?;
    let policy =
        cost::reserve(&mut tx, "openai", "conversation", user, project, request.id).await?;
    tx.commit().await?;
    let key = credentials::load(&db, "openai", policy.credential_version.ok_or(UNAVAILABLE)?).await;
    let response = match &key {
        Ok(key) => {
            provider::Api::openai(key, policy.timeout_seconds)
                .design(provider::DesignInput {
                    model: &policy.model,
                    style: &style,
                    summary: &p.summary,
                    text,
                    specification: parse(&p.specification)?,
                    images: &images,
                })
                .await
        }
        Err(_) => Err(provider::Failure::Rejected),
    };
    let mut tx = db.begin().await?;
    match response {
        Ok(answer) => {
            cost::settle(&mut tx, request.id, "accounted", Some(answer.tokens), None).await?;
            let updated=sqlx::query(
                "UPDATE studio_projects SET specification=$3::jsonb,summary=$4,revision=revision+1,updated_at=now()
                 WHERE id=$1 AND state='draft' AND revision=$2",
            ).bind(project).bind(request.revision).bind(encode(&answer.specification)?).bind(answer.summary)
                .execute(&mut *tx).await?;
            let user_text = if text.is_empty() {
                "Shared reference images."
            } else {
                text
            };
            for (role, message) in [
                ("customer", user_text),
                ("assistant", answer.reply.as_str()),
            ] {
                sqlx::query("INSERT INTO studio_messages(id,project_id,role,body,created_at) VALUES($1,$2,$3,$4,clock_timestamp())")
                    .bind(Uuid::new_v4()).bind(project).bind(role).bind(message).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            if updated.rows_affected() == 0 {
                return Ok(private(json!({"saved":true,"specification_conflict":true})));
            }
            if answer.ready_for_generation
                && mode == "automatic"
                && images.is_empty()
                && p.method == "text"
            {
                let eligible: bool =
                    sqlx::query_scalar("SELECT generation_opt_in FROM studio_projects WHERE id=$1")
                        .bind(project)
                        .fetch_one(&db)
                        .await?;
                if eligible {
                    match jobs::auto_enqueue(&db, user, project, request.id, request.revision + 1)
                        .await
                    {
                        Ok(job) => return Ok(private(json!({"saved":true,"generation_job":job}))),
                        Err(error) => {
                            if operations::refusal(&db, user, project, &error)
                                .await
                                .is_err()
                            {
                                eprintln!(
                                    "Studio automatic generation refusal alert was not recorded"
                                );
                            }
                            return Ok(private(
                                json!({"saved":true,"generation_confirmation_required":true}),
                            ));
                        }
                    }
                }
            }
            Ok(private(
                json!({"saved":true,"generation_confirmation_required":
                mode=="hybrid" && answer.ready_for_generation}),
            ))
        }
        Err(failure) => {
            // A failed moderation or invalid structured reply may have followed a chargeable response.
            cost::settle(&mut tx, request.id, "uncertain", None, None).await?;
            if failure == provider::Failure::Blocked {
                sqlx::query("INSERT INTO studio_safety(project_id,stage,outcome) VALUES($1,'conversation','held')")
                    .bind(project).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            Err(failure.api())
        }
    }
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route("/api/studio/projects/{id}/conversation", post(converse))
}

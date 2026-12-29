use super::*;
use axum::extract::Path;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Ref {
    pub(super) id: Uuid,
    view: String,
}
#[derive(Deserialize)]
struct Generate {
    id: Uuid,
    revision: i64,
    operation: String,
    prompt: String,
    #[serde(default)]
    references: Vec<Ref>,
    confirmed: bool,
    #[serde(default)]
    repeat: bool,
    authorized_units: Option<i32>,
    promo_code: Option<String>,
    promotion_version: Option<String>,
    #[serde(skip)]
    automatic: bool,
    #[serde(skip)]
    processing: Option<processing::Model>,
}
#[derive(Deserialize, Serialize)]
struct Snapshot {
    specification: Value,
    prompt: String,
    references: Vec<Ref>,
    safety_usage: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    processing: Option<processing::Model>,
}

fn validate(input: &mut Generate) -> Result<()> {
    if !input.confirmed {
        return Err(bad());
    }
    validate_references(&input.operation, &input.references)?;
    input.references.sort_by(|a, b| a.view.cmp(&b.view));
    clean(&input.prompt, 900, true)?;
    Ok(())
}

pub(super) fn validate_references(method: &str, references: &[Ref]) -> Result<()> {
    let count = references.len();
    if !matches!(
        (method, count),
        ("text", 0) | ("image", 1) | ("multiview", 2..=4)
    ) {
        return Err(bad());
    }
    if references
        .iter()
        .map(|r| r.id)
        .collect::<std::collections::HashSet<_>>()
        .len()
        != count
        || references
            .iter()
            .any(|r| !provider::VIEWS.contains(&r.view.as_str()))
        || references
            .iter()
            .map(|r| &r.view)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != count
        || (method == "multiview" && !references.iter().any(|r| r.view == "front"))
    {
        return Err(bad());
    }
    Ok(())
}

async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(mut input): Json<Generate>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    validate(&mut input)?;
    let id = match enqueue(&db, user, project, input).await {
        Ok(id) => id,
        Err(error) => {
            if operations::refusal(&db, user, project, &error)
                .await
                .is_err()
            {
                eprintln!("Studio refusal alert was not recorded");
            }
            return Err(error);
        }
    };
    Ok(private(json!({"id":id})))
}

pub(super) async fn auto_enqueue(
    db: &PgPool,
    user: Uuid,
    project: Uuid,
    conversation: Uuid,
    revision: i64,
    method: &str,
    references: Vec<Ref>,
) -> Result<Uuid> {
    let mut request = Generate {
        id: conversation,
        revision,
        operation: method.into(),
        prompt: String::new(),
        references,
        confirmed: true,
        repeat: false,
        authorized_units: Some(0),
        promo_code: None,
        promotion_version: None,
        automatic: true,
        processing: None,
    };
    validate(&mut request)?;
    enqueue(db, user, project, request).await
}

pub(super) async fn enqueue_processing(
    db: &PgPool,
    user: Uuid,
    project: Uuid,
    request: processing::Request,
) -> Result<Uuid> {
    let operation = request.model.operation.name().to_owned();
    enqueue(
        db,
        user,
        project,
        Generate {
            id: request.id,
            revision: request.revision,
            operation,
            prompt: String::new(),
            references: Vec::new(),
            confirmed: true,
            repeat: false,
            authorized_units: Some(request.authorized_units),
            promo_code: request.promo_code,
            promotion_version: request.promotion_version,
            automatic: false,
            processing: Some(request.model),
        },
    )
    .await
}

async fn enqueue(db: &PgPool, user: Uuid, project: Uuid, input: Generate) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    cost::permitted(&mut tx, user).await?;
    let p = projects::lock(&mut tx, project, user).await?;
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM studio_jobs WHERE id=$1 AND project_id=$2")
            .bind(input.id)
            .bind(project)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    if p.revision != input.revision {
        return Err(CHANGED);
    }
    if let Some(source) = input.processing.as_ref() {
        processing::approved(&mut tx, project, source).await?;
    } else if !matches!(p.method.as_str(), "text" | "image" | "multiview") {
        return Err(UNAVAILABLE);
    }
    let ids = input.references.iter().map(|r| r.id).collect::<Vec<_>>();
    let valid: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM studio_files WHERE project_id=$1 AND id=ANY($2) AND kind='reference'",
    )
    .bind(project)
    .bind(&ids)
    .fetch_one(&mut *tx)
    .await?;
    if valid as usize != ids.len() {
        return Err(MISSING);
    }
    let spec = parse(&p.specification)?;
    assistant_policy::require_answers(
        &mut tx,
        if input.processing.is_some() {
            "processing"
        } else {
            &input.operation
        },
        &spec,
    )
    .await?;
    if input.automatic {
        let opted_in: bool = sqlx::query_scalar(
            "SELECT p.method=$2 AND p.generation_opt_in AND s.generation_mode='automatic'
             FROM studio_projects p CROSS JOIN studio_settings s WHERE p.id=$1",
        )
        .bind(project)
        .bind(&input.operation)
        .fetch_one(&mut *tx)
        .await?;
        let ready = ["product_name", "purpose", "functional_requirements"]
            .iter()
            .all(|key| {
                spec[key]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty())
            });
        if !opted_in || !ready {
            return Err(UNAVAILABLE);
        }
    }
    let instructions = input.prompt.trim();
    let prompt = if input.operation == "text" {
        spec::text_prompt(&spec, instructions)?
    } else {
        instructions.to_owned()
    };
    let mut request_fingerprint = json!({"specification":spec,"prompt":instructions,
        "references":input.references,"operation":input.operation});
    if let Some(processing) = &input.processing {
        request_fingerprint["processing"] = json!(processing);
    }
    let fingerprint = digest(&encode(&request_fingerprint)?);
    if !input.repeat {
        let duplicate: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM studio_jobs WHERE project_id=$1 AND dedupe=$2
             AND status NOT IN ('failed','rejected','cancelled') ORDER BY created_at DESC LIMIT 1",
        )
        .bind(project)
        .bind(&fingerprint)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = duplicate {
            return Ok(id);
        }
    }
    let limits:bool=sqlx::query_scalar(
        "SELECT s.queue_limit>(SELECT count(*) FROM studio_jobs WHERE status IN ('queued','submitting','submitted','generating','processing'))
         AND ($3='print_check' OR (
             coalesce(o.generations_per_project,s.project_generations)>(SELECT count(*) FROM studio_jobs WHERE project_id=$1 AND credit_state<>'released')
             AND s.versions_limit>(SELECT count(*) FROM studio_versions WHERE project_id=$1)))
         AND (o.model_jobs_per_day IS NULL OR o.model_jobs_per_day>(SELECT count(*) FROM studio_jobs
              WHERE user_id=$2 AND created_at>=date_trunc('day',now(),'UTC')))
         AND NOT EXISTS(SELECT 1 FROM studio_jobs WHERE user_id=$2 AND status IN ('queued','submitting','submitted','generating','processing','reconcile'))
         FROM studio_settings s LEFT JOIN studio_customer_overrides o ON o.user_id=$2",
    ).bind(project).bind(user).bind(&input.operation).fetch_one(&mut *tx).await?;
    if !limits {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "The Studio queue, project or account limit was reached",
        ));
    }
    membership::ensure_monthly_credit(&mut tx, user).await?;
    let (free, available) = cost::allowance(&mut tx, user).await?;
    let price_operation = if input.repeat {
        "regeneration"
    } else {
        input.operation.as_str()
    };
    let uses_free = free > 0 && input.processing.is_none();
    let price = generation_prices::quote(
        &mut tx,
        user,
        price_operation,
        uses_free,
        input.promo_code.as_deref(),
        true,
    )
    .await?;
    let charge = price.charge;
    if input.automatic && (!uses_free || charge > 0) {
        return Err(Error(
            StatusCode::PAYMENT_REQUIRED,
            "Automatic generation requires a free allowance",
        ));
    }
    if i64::from(charge) > available {
        return Err(Error(
            StatusCode::PAYMENT_REQUIRED,
            "You do not have enough generation credits for this operation",
        ));
    }
    if input.authorized_units.unwrap_or(0) != charge
        || input.promotion_version != promotions::version(price.promotion.as_ref())?
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "The generation credit charge changed. Review the price and confirm again",
        ));
    }
    let allocations = cost::allocate(&mut tx, user, charge).await?;
    let grant = allocations.first().map(|(id, _)| *id);
    let usage = Uuid::new_v4();
    let safety = Uuid::new_v4();
    cost::reserve(
        &mut tx,
        "openai",
        "generation_safety",
        user,
        project,
        safety,
    )
    .await?;
    cost::reserve(&mut tx, "tripo", &input.operation, user, project, usage).await?;
    let snapshot = Snapshot {
        specification: spec,
        prompt,
        references: input.references,
        safety_usage: safety,
        processing: input.processing,
    };
    sqlx::query(
        "INSERT INTO studio_jobs(id,project_id,user_id,operation,usage_id,grant_id,dedupe,snapshot,uses_free_allowance)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8::jsonb,$9)",
    )
    .bind(input.id)
    .bind(project)
    .bind(user)
    .bind(input.operation)
    .bind(usage)
    .bind(grant)
    .bind(fingerprint)
    .bind(encode(&snapshot)?)
    .bind(uses_free)
    .execute(&mut *tx)
    .await?;
    promotions::record_generation(&mut tx, user, input.id, price.promotion.as_ref()).await?;
    for (grant, units) in allocations {
        sqlx::query("INSERT INTO studio_job_credit_allocations(job_id,grant_id,credit_units) VALUES($1,$2,$3)")
            .bind(input.id).bind(grant).bind(units).execute(&mut *tx).await?;
    }
    cost::credit(&mut tx, input.id, "reserve", None, None).await?;
    notify(
        &mut tx,
        user,
        project,
        "generation_queued",
        &format!("queued:{}", input.id),
        "Your 3D generation was queued.",
    )
    .await?;
    tx.commit().await?;
    Ok(input.id)
}

#[derive(FromRow)]
struct Work {
    id: Uuid,
    project_id: Uuid,
    user_id: Uuid,
    operation: String,
    status: String,
    usage_id: Uuid,
    provider_task: Option<Uuid>,
    snapshot: String,
    lease_token: Uuid,
    failures: i32,
    polls: i32,
}
#[derive(FromRow)]
struct Reserved {
    provider: String,
    model: String,
    credential_version: i64,
    timeout_seconds: i32,
    retry_limit: i32,
}

async fn reserved(db: &PgPool, usage: Uuid) -> Result<Reserved> {
    sqlx::query_as(
        "SELECT u.provider,u.model,u.credential_version,p.timeout_seconds,p.retry_limit FROM studio_usage u
         JOIN studio_providers p ON p.name=u.provider WHERE u.id=$1",
    ).bind(usage).fetch_optional(db).await?.ok_or(MISSING)
}

async fn claim(db: &PgPool) -> Result<Option<Work>> {
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let token = Uuid::new_v4();
    let result=sqlx::query_as(
        "UPDATE studio_jobs j SET lease_until=now()+interval '25 minutes',lease_token=$1,
           status=CASE WHEN j.status='queued' THEN 'submitting' ELSE j.status END,updated_at=now()
         FROM (SELECT id,status FROM studio_jobs x WHERE status IN ('queued','submitting','submitted','generating','processing')
           AND (lease_until IS NULL OR lease_until<=now()) AND next_at<=now()
           AND (SELECT count(*) FROM studio_jobs WHERE lease_until>now())<(SELECT concurrency FROM studio_settings)
           AND (x.status<>'queued' OR (SELECT count(*) FROM studio_jobs WHERE status IN
                ('submitting','submitted','generating','processing'))<(SELECT concurrency FROM studio_settings))
           ORDER BY (status='queued'),next_at,created_at LIMIT 1 FOR UPDATE SKIP LOCKED) next
         WHERE j.id=next.id
         RETURNING j.id,j.project_id,j.user_id,j.operation,j.usage_id,j.provider_task,j.snapshot::text AS snapshot,j.lease_token,j.failures,j.polls,next.status",
    ).bind(token).fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    Ok(result)
}

async fn owns_lease(tx: &mut Tx<'_>, work: &Work) -> Result<bool> {
    Ok(
        sqlx::query_scalar(
            "SELECT true FROM studio_jobs WHERE id=$1 AND lease_token=$2 FOR UPDATE",
        )
        .bind(work.id)
        .bind(work.lease_token)
        .fetch_optional(&mut **tx)
        .await?
        .unwrap_or(false),
    )
}

async fn change(
    tx: &mut Tx<'_>,
    work: &Work,
    status: &str,
    progress: i32,
    error: Option<&str>,
    wait: i32,
    poll: bool,
) -> Result<()> {
    sqlx::query(
        "UPDATE studio_jobs SET status=$2,progress=greatest(progress,$3),details=$4,
           next_at=now()+make_interval(secs=>$5::double precision),lease_token=NULL,lease_until=NULL,updated_at=now(),
           failures=CASE WHEN $4::text IS NOT NULL THEN failures+1 ELSE 0 END,polls=polls+$6
         WHERE id=$1",
    ).bind(work.id).bind(status).bind(progress).bind(error).bind(wait).bind(i32::from(poll))
        .execute(&mut **tx).await?;
    Ok(())
}

async fn fail(
    db: &PgPool,
    work: &Work,
    snapshot: &Snapshot,
    ambiguous: bool,
    safety_state: &str,
    notice: &str,
) -> Result<()> {
    let mut tx = db.begin().await?;
    if !owns_lease(&mut tx, work).await? {
        return Ok(());
    }
    let (job_status, usage_status) = if ambiguous {
        ("reconcile", "uncertain")
    } else {
        ("failed", "released")
    };
    cost::settle(&mut tx, work.usage_id, usage_status, None, None).await?;
    cost::settle(&mut tx, snapshot.safety_usage, safety_state, None, None).await?;
    if !ambiguous {
        cost::credit(&mut tx, work.id, "release", None, Some(notice)).await?;
    }
    change(&mut tx, work, job_status, 0, Some(notice), 0, false).await?;
    notify(
        &mut tx,
        work.user_id,
        work.project_id,
        if snapshot.processing.is_some() {
            "processing_failed"
        } else {
            "generation_failed"
        },
        &format!("failure:{}", work.id),
        "Your 3D job needs attention. Check the project for its status.",
    )
    .await?;
    operations::alert(
        &mut tx,
        &format!("generation:{}:{job_status}", work.id),
        job_status,
        notice,
        Some(work.project_id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn submission_allowed(db: &PgPool, work: &Work) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT s.enabled AND t.enabled AND o.enabled
           AND CASE $2 WHEN 'text' THEN t.text_enabled WHEN 'image' THEN t.image_enabled
                        WHEN 'multiview' THEN t.multiview_enabled
                        WHEN 'retopology' THEN t.retopology_enabled
                        WHEN 'texturing' THEN t.texturing_enabled
                        WHEN 'format_conversion' THEN t.format_conversion_enabled
                        WHEN 'smart_uv' THEN t.smart_uv_enabled
                        WHEN 'print_check' THEN t.print_check_enabled
                        WHEN 'print_repair' THEN t.print_repair_enabled
                        WHEN 'mesh_segmentation' THEN t.mesh_segmentation_enabled
                        WHEN 'mesh_completion' THEN t.mesh_completion_enabled ELSE false END
           AND EXISTS(SELECT 1 FROM users WHERE id=$1 AND status='active' AND email_verified_at IS NOT NULL)
           AND NOT EXISTS(SELECT 1 FROM studio_customer_overrides WHERE user_id=$1 AND suspended)
         FROM studio_settings s JOIN studio_providers t ON t.name='tripo'
                                JOIN studio_providers o ON o.name='openai'",
    ).bind(work.user_id).bind(&work.operation).fetch_one(db).await?)
}

async fn start(db: &PgPool, work: &Work, snapshot: &Snapshot, model: Reserved) -> Result<()> {
    if !submission_allowed(db, work).await? {
        return fail(
            db,
            work,
            snapshot,
            false,
            "released",
            "Generation was disabled before submission",
        )
        .await;
    }
    let safety = reserved(db, snapshot.safety_usage).await?;
    let Ok(safety_key) = credentials::load(db, &safety.provider, safety.credential_version).await
    else {
        return fail(
            db,
            work,
            snapshot,
            false,
            "released",
            "Safety credential is unavailable",
        )
        .await;
    };
    let Ok(tripo_key) = credentials::load(db, &model.provider, model.credential_version).await
    else {
        return fail(
            db,
            work,
            snapshot,
            false,
            "released",
            "Generation credential is unavailable",
        )
        .await;
    };
    let mut images = Vec::with_capacity(snapshot.references.len());
    for r in &snapshot.references {
        match files::reference(db, work.project_id, r.id).await {
            Ok(image) => images.push((r.view.clone(), image)),
            Err(_) => {
                return fail(
                    db,
                    work,
                    snapshot,
                    false,
                    "released",
                    "Reference is unavailable",
                )
                .await;
            }
        }
    }
    let safety_text = encode(
        &json!({"prompt":snapshot.prompt,"specification":snapshot.specification,"model_processing":snapshot.processing}),
    )?;
    let mut rule_tx = db.begin().await?;
    if operations::restricted_terms(&mut rule_tx, work.project_id, "generation", &safety_text)
        .await?
    {
        rule_tx.commit().await?;
        return fail(
            db,
            work,
            snapshot,
            false,
            "released",
            "Generation was held by configured safety terms",
        )
        .await;
    }
    rule_tx.commit().await?;
    let refs = images
        .iter()
        .map(|(_, r)| provider::Reference {
            mime: r.mime.clone(),
            bytes: r.bytes.clone(),
        })
        .collect::<Vec<_>>();
    let checked = provider::Api::openai(&safety_key, safety.timeout_seconds)
        .check_generation(&safety.model, &safety_text, &refs)
        .await;
    match checked {
        Ok(tokens) => {
            let mut tx = db.begin().await?;
            if !owns_lease(&mut tx, work).await? {
                return Ok(());
            }
            cost::settle(
                &mut tx,
                snapshot.safety_usage,
                "accounted",
                Some(tokens),
                None,
            )
            .await?;
            tx.commit().await?;
        }
        Err(reason) => {
            sqlx::query(
                "INSERT INTO studio_safety(project_id,stage,outcome) VALUES($1,'generation',$2)",
            )
            .bind(work.project_id)
            .bind(if reason == provider::Failure::Blocked {
                "held"
            } else {
                "check_failed"
            })
            .execute(db)
            .await?;
            return fail(
                db,
                work,
                snapshot,
                false,
                "uncertain",
                "Generation did not pass the mandatory safety check",
            )
            .await;
        }
    }
    drop(refs);
    let api = provider::Api::tripo(&tripo_key, model.timeout_seconds);
    let prepared = if let Some(input) = snapshot.processing.as_ref() {
        if matches!(
            input.operation,
            processing::Operation::MeshCompletion { .. }
        ) {
            match processing::parts::completion_source(
                db,
                work.project_id,
                input.version,
                Some(model.credential_version),
            )
            .await
            {
                Ok(task) => Ok(input.operation.payload(&task.to_string())),
                Err(_) => {
                    return fail(
                        db,
                        work,
                        snapshot,
                        false,
                        "accounted",
                        "The reviewed segmentation is unavailable or has expired",
                    )
                    .await;
                }
            }
        } else {
            match processing::source(db, work.project_id, input.version).await {
                Ok(source) => api.prepare_processing(&input.operation, source).await,
                Err(_) => {
                    return fail(
                        db,
                        work,
                        snapshot,
                        false,
                        "accounted",
                        "The approved model is unavailable",
                    )
                    .await;
                }
            }
        }
    } else {
        api.prepare(&work.operation, &model.model, &snapshot.prompt, &images)
            .await
    };
    let Ok((endpoint, body)) = prepared else {
        return fail(
            db,
            work,
            snapshot,
            false,
            "accounted",
            "Tripo could not prepare the input files",
        )
        .await;
    };
    if !submission_allowed(db, work).await? {
        return fail(
            db,
            work,
            snapshot,
            false,
            "accounted",
            "Generation was disabled before submission",
        )
        .await;
    }
    match api.submit(endpoint, body).await {
        Ok(id) => {
            let mut tx = db.begin().await?;
            if !owns_lease(&mut tx, work).await? {
                return Ok(());
            }
            sqlx::query("UPDATE studio_jobs SET provider_task=$2 WHERE id=$1")
                .bind(work.id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            change(&mut tx, work, "submitted", 0, None, 4, false).await?;
            notify(
                &mut tx,
                work.user_id,
                work.project_id,
                "generation_started",
                &format!("start:{}", work.id),
                "The generation provider accepted your request.",
            )
            .await?;
            tx.commit().await?;
            Ok(())
        }
        Err(reason) => {
            fail(
                db,
                work,
                snapshot,
                reason != provider::Failure::Rejected,
                "accounted",
                if reason == provider::Failure::Rejected {
                    "Tripo rejected the submission"
                } else {
                    "The Tripo submission outcome is unknown"
                },
            )
            .await
        }
    }
}

async fn complete(
    db: &PgPool,
    work: &Work,
    snapshot: &Snapshot,
    task: &provider::Task,
) -> Result<()> {
    let repair = match snapshot.processing.as_ref().map(|input| &input.operation) {
        Some(processing::Operation::PrintRepair { longest_side_mm }) => {
            let Some(report) = task.printability.as_ref() else {
                return fail(
                    db,
                    work,
                    snapshot,
                    true,
                    "accounted",
                    "Tripo repair did not return a valid printability report",
                )
                .await;
            };
            Some((*longest_side_mm, report))
        }
        _ => None,
    };
    let Some(url) = task.model_url.as_deref() else {
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "Tripo completed without a downloadable asset",
        )
        .await;
    };
    let bytes = match provider::download(url).await {
        Ok(bytes) => bytes,
        Err(provider::Failure::Invalid) => {
            return fail(
                db,
                work,
                snapshot,
                true,
                "accounted",
                "The generated asset exceeds the supported file safety policy",
            )
            .await;
        }
        Err(_) => return retry_poll(db, work, snapshot, 6, "Tripo asset download failed").await,
    };
    let processing = snapshot
        .processing
        .as_ref()
        .map(|input| input.operation.clone());
    let result = tokio::task::spawn_blocking(move || match processing {
        Some(operation) => operation.output(bytes),
        None => processing::glb_output(bytes),
    })
    .await
    .map_err(|_| UNAVAILABLE)?;
    let (contents, estimate, artifact) = match result {
        Ok(value) => value,
        Err(_) => {
            return fail(
                db,
                work,
                snapshot,
                true,
                "accounted",
                "The generated asset did not pass model validation",
            )
            .await;
        }
    };
    let mut tx = db.begin().await?;
    if !owns_lease(&mut tx, work).await? {
        return Ok(());
    }
    cart::lock_account(&mut tx, work.user_id).await?;
    let mut p: projects::Project=sqlx::query_as(
        "SELECT id,user_id,title,method,state,revision,specification::text AS specification,summary,active_version
         FROM studio_projects WHERE id=$1 AND state<>'deleted' FOR UPDATE",
    ).bind(work.project_id).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if let Some(source) = snapshot.processing.as_ref() {
        p.active_version = Some(source.version);
    }
    let file = Uuid::new_v4();
    let stored = async {
        files::store(
            &mut tx,
            work.project_id,
            file,
            "generated",
            files::File {
                name: if snapshot.processing.is_some() {
                    "Processed model.glb"
                } else {
                    "Generated preview.glb"
                }
                .into(),
                mime: "model/gltf-binary".into(),
                contents,
            },
        )
        .await?;
        if let Some(artifact) = artifact {
            let id = Uuid::new_v4();
            files::store(&mut tx, work.project_id, id, "generated", artifact).await?;
            Ok::<_, Error>(Some(id))
        } else {
            Ok(None)
        }
    }
    .await;
    let Ok(artifact_id) = stored else {
        tx.rollback().await?;
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "The local storage limit prevented saving the generated asset",
        )
        .await;
    };
    let Ok(version) =
        files::version(&mut tx, &p, file, Some(work.id), json!(snapshot), &estimate).await
    else {
        tx.rollback().await?;
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "The local version limit prevented saving the generated asset",
        )
        .await;
    };
    if let Some(artifact) = artifact_id {
        sqlx::query(
            "INSERT INTO studio_conversion_outputs(project_id,version_id,file_id) VALUES($1,$2,$3)",
        )
        .bind(work.project_id)
        .bind(version)
        .bind(artifact)
        .execute(&mut *tx)
        .await?;
    }
    if let Some((size, report)) = repair {
        save_print_check(&mut tx, work, version, size, report).await?;
    }
    cost::settle(&mut tx, work.usage_id, "accounted", None, Some(task)).await?;
    cost::credit(&mut tx, work.id, "spend", None, None).await?;
    change(&mut tx, work, "review", 100, None, 0, true).await?;
    notify(
        &mut tx,
        work.user_id,
        work.project_id,
        if snapshot.processing.is_some() {
            "processing_completed"
        } else {
            "generation_completed"
        },
        &format!("complete:{}", work.id),
        if snapshot.processing.is_some() {
            "Your 3D model processing finished. Its result is awaiting staff review."
        } else {
            "Your 3D model was generated and is awaiting staff review."
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn complete_print_check(
    db: &PgPool,
    work: &Work,
    snapshot: &Snapshot,
    task: &provider::Task,
    version: Uuid,
    size_mm: u32,
) -> Result<()> {
    let Some(report) = task
        .printability
        .as_ref()
        .filter(|_| task.model_url.is_none() && task.no_charge)
    else {
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "Tripo returned an invalid printability report or unexpected charge",
        )
        .await;
    };
    let mut tx = db.begin().await?;
    if !owns_lease(&mut tx, work).await? {
        return Ok(());
    }
    save_print_check(&mut tx, work, version, size_mm, report).await?;
    cost::settle(&mut tx, work.usage_id, "released", None, Some(task)).await?;
    cost::credit(&mut tx, work.id, "release", None, None).await?;
    change(&mut tx, work, "completed", 100, None, 0, true).await?;
    notify(
        &mut tx,
        work.user_id,
        work.project_id,
        "print_check_completed",
        &format!("complete:{}", work.id),
        if work.operation == "print_repair" {
            "Tripo returned a printability report without a repaired model. Your reserved credits were released."
        } else {
            "Your Studio printability report is ready."
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn save_print_check(
    tx: &mut Tx<'_>,
    work: &Work,
    version: Uuid,
    size_mm: u32,
    report: &provider::Printability,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO studio_print_checks(job_id,project_id,version_id,longest_side_mm,watertight,non_manifold,thinwall_ratio)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
    ).bind(work.id).bind(work.project_id).bind(version).bind(size_mm as i32)
        .bind(report.watertight).bind(report.non_manifold).bind(report.thinwall_ratio).execute(&mut **tx).await?;
    Ok(())
}

async fn retry_poll(
    db: &PgPool,
    work: &Work,
    snapshot: &Snapshot,
    limit: i32,
    reason: &str,
) -> Result<()> {
    if work.failures + 1 >= limit || work.polls >= 300 {
        return fail(db, work, snapshot, true, "accounted", reason).await;
    }
    let mut tx = db.begin().await?;
    if owns_lease(&mut tx, work).await? {
        let backoff = 4 * (1 << work.failures.clamp(0, 5));
        change(&mut tx, work, "processing", 0, Some(reason), backoff, true).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn poll(db: &PgPool, work: &Work, snapshot: &Snapshot, model: Reserved) -> Result<()> {
    if work.polls >= 300 {
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "Provider polling limit was reached",
        )
        .await;
    }
    let id = work.provider_task.ok_or(CHANGED)?;
    let Ok(key) = credentials::load(db, &model.provider, model.credential_version).await else {
        return fail(
            db,
            work,
            snapshot,
            true,
            "accounted",
            "Credential unavailable for the submitted Tripo task",
        )
        .await;
    };
    let task = match provider::Api::tripo(&key, model.timeout_seconds)
        .poll(id)
        .await
    {
        Ok(task) => task,
        Err(_) => {
            return retry_poll(
                db,
                work,
                snapshot,
                model.retry_limit,
                "Tripo temporarily failed to return task status",
            )
            .await;
        }
    };
    let part_processing = matches!(
        work.operation.as_str(),
        "mesh_segmentation" | "mesh_completion"
    );
    if part_processing && task.kind.as_deref() != Some(work.operation.as_str()) {
        return retry_poll(
            db,
            work,
            snapshot,
            model.retry_limit,
            "Tripo returned a different task type",
        )
        .await;
    }
    match task.status.as_str() {
        "queued" | "running" | "processing" | "pending" | "generating" => {
            let mut tx = db.begin().await?;
            if owns_lease(&mut tx, work).await? {
                change(&mut tx, work, "generating", task.progress, None, 6, true).await?;
            }
            tx.commit().await?;
            Ok(())
        }
        "success" => match snapshot.processing.as_ref() {
            Some(processing::Model {
                version,
                operation: processing::Operation::PrintCheck { longest_side_mm },
            }) => complete_print_check(db, work, snapshot, &task, *version, *longest_side_mm).await,
            Some(processing::Model {
                version,
                operation: processing::Operation::PrintRepair { longest_side_mm },
            }) if task.model_url.is_none() => {
                complete_print_check(db, work, snapshot, &task, *version, *longest_side_mm).await
            }
            _ => complete(db, work, snapshot, &task).await,
        },
        "failed" | "cancelled" | "banned" | "expired" => {
            if matches!(work.operation.as_str(), "print_check" | "print_repair") {
                return fail(
                    db,
                    work,
                    snapshot,
                    !task.no_charge,
                    "accounted",
                    "Tripo reported a terminal print processing failure",
                )
                .await;
            }
            let mut tx = db.begin().await?;
            if owns_lease(&mut tx, work).await? {
                // Only release a part-processing credit when Tripo explicitly reports no charge.
                let free_failure = part_processing
                    && task.no_charge
                    && (task.credits.is_some() || task.cost.is_some());
                let (usage, credit) = if free_failure {
                    ("released", "release")
                } else {
                    ("accounted", "spend")
                };
                cost::settle(&mut tx, work.usage_id, usage, None, Some(&task)).await?;
                cost::credit(&mut tx, work.id, credit, None, None).await?;
                change(
                    &mut tx,
                    work,
                    "failed",
                    task.progress,
                    Some("Provider reported a terminal failure"),
                    0,
                    true,
                )
                .await?;
                notify(&mut tx,work.user_id,work.project_id,"generation_failed",&format!("failure:{}",work.id),
                    "The provider could not finish your generation. Contact Ravan3D if you need help.").await?;
            }
            tx.commit().await?;
            Ok(())
        }
        _ => {
            retry_poll(
                db,
                work,
                snapshot,
                model.retry_limit,
                "Tripo returned an unrecognized state",
            )
            .await
        }
    }
}

async fn process(db: &PgPool, work: &Work) -> Result<()> {
    let snapshot: Snapshot = serde_json::from_str(&work.snapshot).map_err(|_| UNAVAILABLE)?;
    if work.status == "submitting" {
        return fail(
            db,
            work,
            &snapshot,
            true,
            "uncertain",
            "Worker stopped during submission. Reconcile before retrying.",
        )
        .await;
    }
    let model = reserved(db, work.usage_id).await?;
    if work.status == "queued" {
        start(db, work, &snapshot, model).await
    } else {
        poll(db, work, &snapshot, model).await
    }
}

pub(super) async fn worker(db: PgPool) {
    let mut clock = tokio::time::interval(std::time::Duration::from_secs(3));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tasks = tokio::task::JoinSet::new();
    let mut tick = 0_u32;
    loop {
        clock.tick().await;
        while tasks.try_join_next().is_some() {}
        if tick.is_multiple_of(40) {
            if operations::maintenance(&db).await.is_err() {
                eprintln!("Studio operational maintenance failed");
            }
            if files::cleanup(&db).await.is_err() {
                eprintln!("Studio retention cycle failed");
            }
            if sqlx::query(
                "UPDATE studio_usage SET status='uncertain',settled_at=now() WHERE operation='conversation'
                 AND status='reserved' AND created_at<now()-interval '15 minutes'",
            ).execute(&db).await.is_err(){eprintln!("Studio conversation recovery failed");}
        }
        tick = tick.wrapping_add(1);
        while tasks.len() < 8 {
            match claim(&db).await {
                Ok(Some(work)) => {
                    let db = db.clone();
                    tasks.spawn(async move {
                        if process(&db,&work).await.is_err() {
                            eprintln!("Studio job {} stopped before its next transition",work.id);
                            // Uncertain submissions never return to queued. Polls can resume.
                            let _=sqlx::query("UPDATE studio_jobs SET lease_until=now(),next_at=now()+interval '20 seconds'
                                               WHERE id=$1 AND lease_token=$2")
                                .bind(work.id).bind(work.lease_token).execute(&db).await;
                        }
                    });
                }
                Ok(None) => break,
                Err(_) => {
                    eprintln!("Studio worker could not claim a job");
                    break;
                }
            }
        }
    }
}

async fn cancel(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let result: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE studio_jobs SET status='cancelled',updated_at=now()
         WHERE id=$1 AND project_id=$2 AND user_id=$3 AND status='queued'
         RETURNING usage_id,snapshot::text",
    )
    .bind(id)
    .bind(project)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let (usage, raw) = result.ok_or(CHANGED)?;
    let snapshot: Snapshot = serde_json::from_str(&raw).map_err(|_| UNAVAILABLE)?;
    for id in [usage, snapshot.safety_usage] {
        cost::settle(&mut tx, id, "released", None, None).await?;
    }
    cost::credit(
        &mut tx,
        id,
        "release",
        Some(user),
        Some("Cancelled before submission"),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Reconcile {
    reason: String,
    task: Option<Uuid>,
    release: bool,
}
async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Reconcile>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.finance").await?;
    let reason = clean(&input.reason, 1000, false)?;
    if input.release == input.task.is_some() {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let job:Option<(Uuid,Option<Uuid>)>=sqlx::query_as(
        "SELECT usage_id,provider_task FROM studio_jobs WHERE id=$1 AND status='reconcile' FOR UPDATE",
    ).bind(id).fetch_optional(&mut *tx).await?;
    let (usage, old) = job.ok_or(CHANGED)?;
    if let Some(task) = input.task {
        if old.is_some_and(|x| x != task) {
            return Err(CHANGED);
        }
        sqlx::query("UPDATE studio_jobs SET status='submitted',provider_task=$2,next_at=now(),polls=0,failures=0,
                     lease_until=NULL,lease_token=NULL,updated_at=now() WHERE id=$1")
            .bind(id).bind(task).execute(&mut *tx).await?;
    } else {
        if old.is_some() {
            return Err(CHANGED);
        }
        cost::settle(&mut tx, usage, "released", None, None).await?;
        cost::credit(&mut tx, id, "release", Some(actor), Some(reason)).await?;
        sqlx::query("UPDATE studio_jobs SET status='failed',updated_at=now() WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    audit(
        &mut tx,
        actor,
        "studio.job.reconcile",
        json!({"job":id,"task":input.task,"released":input.release,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/projects/{project}/generate", post(submit))
        .route(
            "/api/studio/projects/{project}/jobs/{id}/cancel",
            post(cancel),
        )
        .route("/api/admin/studio/jobs/{id}/reconcile", post(reconcile))
}

#[cfg(test)]
#[path = "job_tests.rs"]
mod tests;

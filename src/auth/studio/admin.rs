use super::*;
use crate::auth::manufacturing::pricing;
use axum::extract::{Path, Query};

fn admin_input(error: sqlx::Error) -> Error {
    if error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|code| code.starts_with("22") || code == "23514" || code == "23502")
    {
        return bad();
    }
    error.into()
}

async fn configuration(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.configure").await?;
    let raw:String=sqlx::query_scalar(
        "SELECT jsonb_build_object('settings',to_jsonb(s)-'singleton',
         'providers',(SELECT jsonb_agg(to_jsonb(p)-'credential_version' ||
             jsonb_build_object('credential_configured',p.credential_version IS NOT NULL) ORDER BY p.name) FROM studio_providers p),
         'materials',(SELECT coalesce(jsonb_agg(m ORDER BY m.name),'[]') FROM studio_materials m),
         'professional_policy',(SELECT to_jsonb(p)-'singleton' FROM studio_professional_policy p))::text FROM studio_settings s",
    ).fetch_one(&db).await?;
    let mut value = parse(&raw)?;
    value["available_models"] =
        json!({"openai":provider::OPENAI_MODELS,"tripo":provider::TRIPO_MODELS});
    value["assistant_fields"] = json!(spec::assistant_fields());
    value["assistant_methods"] = json!(assistant_policy::METHODS);
    value["capabilities"] = json!({
        "openai":["design conversation","image understanding","structured output","safety classification"],
        "tripo":["text-to-3D","image-to-3D","multiview-to-3D","retopology","texturing","format_conversion","smart_uv","print_check","print_repair","mesh_segmentation","mesh_completion"],
        "local":["GLB, binary STL and triangular OBJ intake","deterministic scaling after model review"]
    });
    Ok(private(value))
}

async fn save_settings(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Value>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    assistant_policy::validate_settings(&input)?;
    for (field, limit) in [
        ("assistant_name", 80),
        ("welcome", 500),
        ("instructions", 2400),
        ("additional_safety_terms", 2000),
        ("suggested_prompts", 2000),
    ] {
        clean(
            input[field].as_str().ok_or_else(bad)?,
            limit,
            field == "additional_safety_terms",
        )?;
    }
    if let Some(address) = input["admin_email"].as_str() {
        email(address)?;
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let previous: String = sqlx::query_scalar("SELECT to_jsonb(s)::text FROM studio_settings s")
        .fetch_one(&mut *tx)
        .await?;
    let row:Option<(i64,String)>=sqlx::query_as(
        "UPDATE studio_settings s SET revision=s.revision+1,enabled=v.enabled,professional=v.professional,
           catalog=v.catalog,uploaded_models=v.uploaded_models,free_allowance=v.free_allowance,recurrence=v.recurrence,
           free_lifetime_days=CASE WHEN $1::jsonb ? 'free_lifetime_days' THEN v.free_lifetime_days ELSE s.free_lifetime_days END,
           projects_limit=v.projects_limit,versions_limit=v.versions_limit,storage_bytes=v.storage_bytes,
           retention_days=v.retention_days,queue_limit=v.queue_limit,concurrency=v.concurrency,
           project_generations=v.project_generations,conversations_per_day=v.conversations_per_day,
           assistant_name=v.assistant_name,welcome=v.welcome,instructions=v.instructions,
           customer_email=v.customer_email,failure_email=v.failure_email,admin_email=v.admin_email,
           pricing_visibility=v.pricing_visibility,additional_safety_terms=v.additional_safety_terms,suggested_prompts=v.suggested_prompts,
           generation_mode=coalesce(v.generation_mode,s.generation_mode),
           assistant_language=coalesce(v.assistant_language,s.assistant_language),
           assistant_templates=coalesce(v.assistant_templates,s.assistant_templates),
           required_design_questions=coalesce(v.required_design_questions,s.required_design_questions),
           required_design_questions_by_method=coalesce(v.required_design_questions_by_method,s.required_design_questions_by_method),
           assistant_project_tokens=coalesce(v.assistant_project_tokens,s.assistant_project_tokens),
           assistant_output_tokens=coalesce(v.assistant_output_tokens,s.assistant_output_tokens)
         FROM jsonb_populate_record(NULL::studio_settings,$1::jsonb) v WHERE v.revision=s.revision
         RETURNING s.revision,to_jsonb(s)::text",
    ).bind(encode(&input)?).fetch_optional(&mut *tx).await.map_err(admin_input)?;
    let (revision, snapshot) = row.ok_or(CHANGED)?;
    sqlx::query(
        "INSERT INTO studio_settings_history(revision,settings,changed_by) VALUES($1,$2::jsonb,$3)",
    )
    .bind(revision)
    .bind(&snapshot)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "studio.settings",
        json!({"before":parse(&previous)?,"after":parse(&snapshot)?}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_provider(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(name): Path<String>,
    Json(input): Json<Value>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let models = match name.as_str() {
        "openai" => provider::OPENAI_MODELS,
        "tripo" => provider::TRIPO_MODELS,
        _ => return Err(MISSING),
    };
    let model = input["model"]
        .as_str()
        .filter(|s| models.contains(s))
        .ok_or_else(bad)?;
    let enabled = input["enabled"].as_bool().ok_or_else(bad)?;
    let number = |field: &str| input[field].as_i64().ok_or_else(bad);
    let reserve = number("reserve_micros")?;
    if enabled
        && (reserve <= 0
            || reserve > number("daily_micros")?
            || reserve > number("monthly_micros")?
            || reserve > number("customer_daily_micros")?
            || !credentials::configured())
    {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "Set positive provider budgets and configure the encryption key before enabling",
        ));
    }
    if enabled && name == "openai" {
        let ceiling = i128::from(number("input_micros_per_million")?) * 20_000
            + i128::from(number("output_micros_per_million")?) * 1_800;
        if i128::from(reserve) * 1_000_000 < ceiling {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "Raise the reservation to cover the configured model rate",
            ));
        }
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let old:String=sqlx::query_scalar("SELECT (to_jsonb(p)-'credential_version')::text FROM studio_providers p WHERE name=$1 FOR UPDATE")
        .bind(&name).fetch_one(&mut *tx).await?;
    let updated:Option<String>=sqlx::query_scalar(
        "UPDATE studio_providers p SET enabled=v.enabled,model=$3,timeout_seconds=v.timeout_seconds,retry_limit=v.retry_limit,
            daily_micros=v.daily_micros,monthly_micros=v.monthly_micros,customer_daily_micros=v.customer_daily_micros,
            reserve_micros=v.reserve_micros,input_micros_per_million=v.input_micros_per_million,
            output_micros_per_million=v.output_micros_per_million,text_enabled=v.text_enabled,
            image_enabled=v.image_enabled,multiview_enabled=v.multiview_enabled,
            retopology_enabled=coalesce(v.retopology_enabled,p.retopology_enabled),
            texturing_enabled=coalesce(v.texturing_enabled,p.texturing_enabled),
            format_conversion_enabled=coalesce(v.format_conversion_enabled,p.format_conversion_enabled),
            smart_uv_enabled=coalesce(v.smart_uv_enabled,p.smart_uv_enabled),
            print_check_enabled=coalesce(v.print_check_enabled,p.print_check_enabled),
            print_repair_enabled=coalesce(v.print_repair_enabled,p.print_repair_enabled),
            mesh_segmentation_enabled=coalesce(v.mesh_segmentation_enabled,p.mesh_segmentation_enabled),
            mesh_completion_enabled=coalesce(v.mesh_completion_enabled,p.mesh_completion_enabled)
         FROM jsonb_populate_record(NULL::studio_providers,$2::jsonb) v
           WHERE p.name=$1 AND (NOT v.enabled OR p.credential_version IS NOT NULL)
         RETURNING (to_jsonb(p)-'credential_version')::text",
    ).bind(&name).bind(encode(&input)?).bind(model).fetch_optional(&mut *tx).await.map_err(admin_input)?;
    audit(
        &mut tx,
        actor,
        "studio.provider.configure",
        json!({"provider":name,"before":parse(&old)?,"after":parse(&updated.ok_or(CHANGED)?)?}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Credential {
    key: Option<String>,
    password: String,
}
async fn credential(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(name): Path<String>,
    Json(input): Json<Credential>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.credentials").await?;
    limit(&db, &format!("studio-credentials:{actor}")).await?;
    let password: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(actor)
        .fetch_one(&db)
        .await?;
    if !verify(input.password, password).await {
        return Err(denied());
    }
    if !matches!(name.as_str(), "openai" | "tripo") {
        return Err(MISSING);
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let now = if let Some(key) = input.key {
        let key = clean(&key, 512, false)?;
        if key.len() < 16 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(bad());
        }
        let (nonce, seal) = credentials::seal(&name, key)?;
        let version=sqlx::query_scalar(
            "INSERT INTO studio_credentials(provider,nonce,sealed) VALUES($1,$2,$3) RETURNING version",
        ).bind(&name).bind(nonce.to_vec()).bind(seal).fetch_one(&mut *tx).await?;
        Some(version)
    } else {
        None::<i64>
    };
    sqlx::query("UPDATE studio_providers SET credential_version=$2,enabled=enabled AND $2 IS NOT NULL WHERE name=$1")
        .bind(&name).bind(now).execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.provider.credential",
        json!({"provider":name,"configured":now.is_some()}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn connection(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.credentials").await?;
    limit(&db, &format!("studio-provider-test:{actor}:{name}")).await?;
    let config = cost::provider(&db, &name).await?;
    let key = credentials::load(&db, &name, config.credential_version.ok_or(UNAVAILABLE)?).await?;
    let api = if name == "openai" {
        provider::Api::openai(&key, config.timeout_seconds)
    } else {
        provider::Api::tripo(&key, config.timeout_seconds)
    };
    api.test_connection(&name, &config.model)
        .await
        .map_err(|e| e.api())?;
    let mut tx = db.begin().await?;
    audit(
        &mut tx,
        actor,
        "studio.provider.connection",
        json!({"provider":name}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Allowance {
    free_allowance: Option<i32>,
    #[serde(default, deserialize_with = "optional_customer_limit")]
    free_lifetime_days: Option<Option<i32>>,
    #[serde(default, deserialize_with = "optional_customer_limit")]
    generations_per_project: Option<Option<i32>>,
    #[serde(default, deserialize_with = "optional_customer_limit")]
    model_jobs_per_day: Option<Option<i32>>,
    #[serde(default, deserialize_with = "optional_customer_limit")]
    conversations_per_day: Option<Option<i32>>,
    #[serde(default, deserialize_with = "optional_customer_limit")]
    pricing_visibility: Option<Option<String>>,
    daily_micros: Option<i64>,
    suspended: bool,
    reason: String,
}
async fn allowance_detail(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.allowances").await?;
    let row: String = sqlx::query_scalar(
        "SELECT coalesce((to_jsonb(o)-'user_id'-'reason'-'updated_at')::text,'{}')
         FROM users u LEFT JOIN studio_customer_overrides o ON o.user_id=u.id WHERE u.id=$1",
    )
    .bind(user)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    Ok(private(parse(&row)?))
}

fn optional_customer_limit<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

async fn allowance(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
    Json(input): Json<Allowance>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.allowances").await?;
    let reason = clean(&input.reason, 1000, false)?;
    let pricing_visibility = input
        .pricing_visibility
        .as_ref()
        .and_then(|value| value.as_deref());
    if pricing_visibility.is_some_and(|value| !matches!(value, "total" | "basic" | "detailed")) {
        return Err(bad());
    }
    let limits = [
        input.generations_per_project,
        input.model_jobs_per_day,
        input.conversations_per_day,
    ];
    if limits
        .into_iter()
        .flatten()
        .flatten()
        .any(|n| !(0..=100).contains(&n))
    {
        return Err(bad());
    }
    if input
        .free_allowance
        .is_some_and(|x| !(0..=1000).contains(&x))
        || input
            .free_lifetime_days
            .flatten()
            .is_some_and(|days| !(1..=3650).contains(&days))
        || input
            .daily_micros
            .is_some_and(|x| !(0..=1_000_000_000_000).contains(&x))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let before: Option<String> = sqlx::query_scalar(
        "SELECT to_jsonb(o)::text FROM studio_customer_overrides o WHERE user_id=$1",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let changed: Option<String> = sqlx::query_scalar(
        "INSERT INTO studio_customer_overrides(user_id,free_allowance,daily_micros,suspended,reason,
             free_lifetime_days,generations_per_project,model_jobs_per_day,conversations_per_day,pricing_visibility)
         SELECT id,$2,$3,$4,$5,$6,$8,$10,$12,$14 FROM users WHERE id=$1
         ON CONFLICT(user_id) DO UPDATE SET free_allowance=EXCLUDED.free_allowance,daily_micros=EXCLUDED.daily_micros,
             suspended=EXCLUDED.suspended,reason=EXCLUDED.reason,updated_at=now(),
             free_lifetime_days=CASE WHEN $7 THEN EXCLUDED.free_lifetime_days ELSE studio_customer_overrides.free_lifetime_days END,
             generations_per_project=CASE WHEN $9 THEN EXCLUDED.generations_per_project ELSE studio_customer_overrides.generations_per_project END,
             model_jobs_per_day=CASE WHEN $11 THEN EXCLUDED.model_jobs_per_day ELSE studio_customer_overrides.model_jobs_per_day END,
             conversations_per_day=CASE WHEN $13 THEN EXCLUDED.conversations_per_day ELSE studio_customer_overrides.conversations_per_day END,
             pricing_visibility=CASE WHEN $15 THEN EXCLUDED.pricing_visibility ELSE studio_customer_overrides.pricing_visibility END
         RETURNING to_jsonb(studio_customer_overrides)::text",
    ).bind(user).bind(input.free_allowance).bind(input.daily_micros).bind(input.suspended).bind(reason)
        .bind(input.free_lifetime_days.flatten()).bind(input.free_lifetime_days.is_some())
        .bind(input.generations_per_project.flatten()).bind(input.generations_per_project.is_some())
        .bind(input.model_jobs_per_day.flatten()).bind(input.model_jobs_per_day.is_some())
        .bind(input.conversations_per_day.flatten()).bind(input.conversations_per_day.is_some())
        .bind(pricing_visibility).bind(input.pricing_visibility.is_some())
        .fetch_optional(&mut *tx).await?;
    let after = parse(&changed.ok_or(MISSING)?)?;
    audit(&mut tx,actor,"studio.allowance.override",json!({"user":user,"before":before.as_deref().map(parse).transpose()?,
      "free":input.free_allowance,"budget_micros":input.daily_micros,"suspended":input.suspended,"reason":reason,
      "free_lifetime_days":after["free_lifetime_days"],"generations_per_project":after["generations_per_project"],
      "model_jobs_per_day":after["model_jobs_per_day"],"conversations_per_day":after["conversations_per_day"],
      "pricing_visibility":after["pricing_visibility"]})).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Grant {
    amount: i32,
    expires_days: Option<i32>,
    reason: String,
}
async fn grant(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
    Json(input): Json<Grant>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.allowances").await?;
    let reason = clean(&input.reason, 1000, false)?;
    if !(1..=1000).contains(&input.amount)
        || input.expires_days.is_some_and(|d| !(1..=3650).contains(&d))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    let id = Uuid::new_v4();
    let changed = sqlx::query(
        "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
         SELECT $1,id,$3,$4,$5,now()+make_interval(days=>$6) FROM users WHERE id=$2",
    )
    .bind(id)
    .bind(user)
    .bind(actor)
    .bind(input.amount)
    .bind(reason)
    .bind(input.expires_days)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(
        &mut tx,
        actor,
        "studio.allowance.grant",
        json!({"user":user,"grant":id,"amount":input.amount,
        "expires_days":input.expires_days,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Queue {
    page: Option<i32>,
    q: Option<String>,
    state: Option<String>,
}
async fn queue(State(db): State<PgPool>, h: HeaderMap, Query(q): Query<Queue>) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    let page = q.page.unwrap_or(1);
    let query = clean(q.q.as_deref().unwrap_or(""), 120, true)?;
    let state = clean(q.state.as_deref().unwrap_or(""), 30, true)?;
    if !(1..=100).contains(&page) {
        return Err(bad());
    }
    let rows:String=sqlx::query_scalar(
        "SELECT coalesce(json_agg(t),'[]')::text FROM (
         SELECT p.id,p.title,p.method,p.state,p.updated_at,p.user_id,u.email,p.catalog_product,
          (SELECT jsonb_build_object('id',j.id,'status',j.status,'operation',j.operation,'provider_task',j.provider_task,
            'progress',j.progress,'created_at',j.created_at,'details',j.details,'polls',j.polls,'credit_state',j.credit_state)
            FROM studio_jobs j WHERE j.project_id=p.id ORDER BY j.created_at DESC LIMIT 1) AS job,
          (SELECT jsonb_build_object('id',r.id,'kind',r.kind,'state',r.state,'assigned_to',r.assigned_to,'private_note',r.private_note)
           FROM studio_service_requests r WHERE r.project_id=p.id ORDER BY r.created_at DESC LIMIT 1) AS request
         FROM studio_projects p JOIN users u ON u.id=p.user_id WHERE p.state<>'deleted'
         AND strpos(lower(p.title||' '||u.email),lower($1))>0
         AND ($2='' OR EXISTS(SELECT 1 FROM studio_jobs j WHERE j.project_id=p.id AND j.status=$2)
                    OR EXISTS(SELECT 1 FROM studio_service_requests r WHERE r.project_id=p.id AND r.state=$2))
         ORDER BY p.updated_at DESC,p.id LIMIT 26 OFFSET $3) t",
    ).bind(query).bind(state).bind((page-1)*25).fetch_one(&db).await?;
    let mut items: Vec<Value> = serde_json::from_str(&rows).map_err(|_| UNAVAILABLE)?;
    let more = items.len() > 25;
    items.truncate(25);
    Ok(private(
        json!({"items":items,"has_more":more&&page<100,"page":page}),
    ))
}
async fn project(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    staff::permission(&db, &h, "studio.review").await?;
    let finance = match staff::permission(&db, &h, "studio.finance").await {
        Ok(_) => true,
        Err(error) if error.0 == StatusCode::UNAUTHORIZED => false,
        Err(error) => return Err(error),
    };
    projects::detail(&db, id, None, finance).await
}

#[derive(Deserialize)]
struct Review {
    decision: String,
    note: String,
    approved_weight_g: Option<i32>,
}
async fn review(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, id)): Path<(Uuid, Uuid)>,
    Json(input): Json<Review>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    let note = clean(&input.note, 2400, false)?;
    if !matches!(input.decision.as_str(), "approved" | "rejected" | "changes")
        || input
            .approved_weight_g
            .is_some_and(|grams| input.decision != "approved" || !(1..=1_000_000).contains(&grams))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let target:Option<(Uuid,Option<Uuid>)>=sqlx::query_as(
        "SELECT p.user_id,v.job_id FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
         WHERE v.id=$1 AND p.id=$2 AND p.state<>'deleted' FOR UPDATE OF v",
    ).bind(id).bind(project).fetch_optional(&mut *tx).await?;
    let (user, job) = target.ok_or(MISSING)?;
    let inserted:i64=sqlx::query_scalar("INSERT INTO studio_reviews(version_id,actor,decision,note,approved_weight_g) VALUES($1,$2,$3,$4,$5) RETURNING id")
        .bind(id).bind(actor).bind(&input.decision).bind(note).bind(input.approved_weight_g).fetch_one(&mut *tx).await?;
    if let Some(job) = job {
        let state = match input.decision.as_str() {
            "approved" => "approved",
            "rejected" => "rejected",
            _ => "review",
        };
        sqlx::query("UPDATE studio_jobs SET status=$2,updated_at=now() WHERE id=$1")
            .bind(job)
            .bind(state)
            .execute(&mut *tx)
            .await?;
    }
    let event = if input.decision == "approved" {
        "design_approved"
    } else {
        "design_review"
    };
    notify(
        &mut tx,
        user,
        project,
        event,
        &format!("review:{inserted}"),
        "Staff reviewed a model version in your Studio project.",
    )
    .await?;
    audit(
        &mut tx,
        actor,
        "studio.model.review",
        json!({"version":id,"decision":input.decision,"reason":note,"approved_weight_g":input.approved_weight_g}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Assignment {
    staff_id: Option<Uuid>,
    assignment_token: Option<Uuid>,
    note: String,
}
async fn assign(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Assignment>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    let note = clean(&input.note, 2400, true)?;
    let mut tx = db.begin().await?;
    let row:Option<(Uuid,Uuid,Uuid,Option<Uuid>)>=sqlx::query_as(
        "WITH previous AS (
             SELECT id,assigned_to FROM studio_service_requests WHERE id=$1 FOR UPDATE
         )
         UPDATE studio_service_requests r SET assigned_to=$2,private_note=$3,
           assignment_token=gen_random_uuid(),
           state=CASE WHEN r.state='requested' AND $2::uuid IS NOT NULL THEN 'assigned' ELSE r.state END
         FROM studio_projects p,previous WHERE r.id=previous.id AND p.id=r.project_id AND p.state='draft'
           AND r.kind='professional' AND r.state IN ('requested','assigned','changes','quoted','accepted')
           AND (r.assignment_token=$4 OR ($4::uuid IS NULL AND r.assigned_to IS NULL AND $2 IS NOT NULL))
           AND NOT EXISTS (SELECT 1 FROM studio_design_completions c WHERE c.request_id=r.id)
           AND ($2 IS NULL OR EXISTS(SELECT 1 FROM users u JOIN user_roles ur ON ur.user_id=u.id JOIN roles roles ON roles.id=ur.role_id
                     JOIN role_permissions rp ON rp.role_id=roles.id JOIN permissions perm ON perm.id=rp.permission_id
                     WHERE u.id=$2 AND roles.is_staff AND u.status='active' AND u.email_verified_at IS NOT NULL AND perm.name=$5))
         RETURNING p.id,p.user_id,r.assignment_token,previous.assigned_to",
    ).bind(id).bind(input.staff_id).bind(note).bind(input.assignment_token)
        .bind(design_revisions::DESIGNER).fetch_optional(&mut *tx).await?;
    let (project, user, assignment_token, previous) = row.ok_or(CHANGED)?;
    if previous != input.staff_id {
        let (event, message) = match (previous, input.staff_id) {
            (None, Some(_)) => (
                "designer_assigned",
                "A designer has been assigned to your design request.",
            ),
            (Some(_), Some(_)) => (
                "designer_reassigned",
                "A different designer is now assigned to your design request.",
            ),
            (_, None) => (
                "designer_unassigned",
                "Your design request is waiting for a designer assignment.",
            ),
        };
        notify(
            &mut tx,
            user,
            project,
            event,
            &format!("assign:{id}:{assignment_token}"),
            message,
        )
        .await?;
    }
    audit(
        &mut tx,
        actor,
        "studio.service.assign",
        json!({"id":id,"assigned_to":input.staff_id,"assignment_token":assignment_token}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct StaffText {
    body: String,
}
async fn message(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(input): Json<StaffText>,
) -> Result<StatusCode> {
    origin(&h)?;
    staff::permission(&db, &h, "studio.review").await?;
    let body = clean(&input.body, 2400, false)?;
    let mut tx = db.begin().await?;
    let user: Uuid =
        sqlx::query_scalar("SELECT user_id FROM studio_projects WHERE id=$1 AND state<>'deleted'")
            .bind(project)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    services::save_message(&mut tx, project, "staff", body).await?;
    notify(
        &mut tx,
        user,
        project,
        "staff_message",
        &format!("message:{}", Uuid::new_v4()),
        "A staff member sent a design message.",
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Quote {
    cents: i64,
    note: String,
    days: i32,
    version: Option<Uuid>,
    fees: Option<design_payments::Fees>,
    partner_price: Option<pricing::Inputs>,
    pricing: Option<service_pricing::Pricing>,
    #[serde(default)]
    components: Vec<estimate::Component>,
    #[serde(default)]
    assembly_unit_cents: i64,
}
#[derive(sqlx::FromRow)]
struct QuoteRequest {
    project: Uuid,
    customer: Uuid,
    title: String,
    kind: String,
    snapshot: String,
    prior_version: Option<Uuid>,
    requested_quantity: Option<i32>,
}

async fn quote(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Quote>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.review").await?;
    if !(0..=100_000_000).contains(&input.cents) || !(1..=365).contains(&input.days) {
        return Err(bad());
    }
    let note = clean(&input.note, 2400, false)?;
    if input.partner_price.is_some() {
        staff::permission(&db, &h, "manufacturing.quotes.manage").await?;
    }
    let mut tx = db.begin().await?;
    let row: Option<QuoteRequest> = sqlx::query_as(
        "SELECT p.id AS project,p.user_id AS customer,p.title,r.kind,
             (CASE WHEN r.specification ?| ARRAY['manufacturing_options','professional_source']
                    THEN r.specification ELSE p.specification END)::text AS snapshot,
             r.version_id AS prior_version,(r.specification->>'quantity')::integer AS requested_quantity
         FROM studio_service_requests r JOIN studio_projects p ON p.id=r.project_id
         WHERE r.id=$1 AND r.state IN ('requested','assigned','changes','quoted') AND p.state<>'deleted' FOR UPDATE OF r",
    ).bind(id).fetch_optional(&mut *tx).await?;
    let QuoteRequest {
        project,
        customer: user,
        title,
        kind,
        snapshot,
        prior_version: prior,
        requested_quantity,
    } = row.ok_or(CHANGED)?;
    let supplier = if let Some(details) = input.partner_price.as_ref() {
        if kind != "manufacturing" || input.fees.is_some() {
            return Err(bad());
        }
        let p = pricing::price(&mut tx, id, details).await?;
        if Some(p.amount) != details.expected_cents || input.version.is_some_and(|v| v != p.version)
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "Review the latest calculated partner price",
            ));
        }
        Some(p)
    } else {
        None
    };
    let version = supplier
        .as_ref()
        .map(|price| price.version)
        .or(input.version)
        .or(prior);
    let mut specification = parse(&snapshot)?;
    if (specification.get("manufacturing_options").is_some()
        || specification.get("professional_source").is_some())
        && version != prior
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "The manufacturing request is tied to its approved model version",
        ));
    }
    let (geometry, approved_weight): (Option<String>, Option<i32>) = if let Some(version) = version
    {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM studio_versions WHERE id=$1 AND project_id=$2 FOR SHARE",
        )
        .bind(version)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(MISSING)?;
        let result: Option<(Option<String>, Option<i32>)> = sqlx::query_as(
            "SELECT v.geometry::text,r.approved_weight_g FROM studio_versions v
             LEFT JOIN LATERAL (SELECT decision,approved_weight_g FROM studio_reviews
                  WHERE version_id=v.id ORDER BY id DESC LIMIT 1) r ON true
             WHERE v.id=$1 AND v.project_id=$2 AND ($3<>'manufacturing' OR r.decision='approved')",
        )
        .bind(version)
        .bind(project)
        .bind(&kind)
        .fetch_optional(&mut *tx)
        .await?;
        result.ok_or(Error(
            StatusCode::CONFLICT,
            "Manufacturing quotes need a staff-approved project model",
        ))?
    } else {
        if kind == "manufacturing" {
            return Err(bad());
        }
        (None, None)
    };
    let (amount, deposit, fees) = if let Some(fees) = input.fees {
        if kind != "professional" {
            return Err(bad());
        }
        design_payments::charges(&mut tx, fees).await?
    } else {
        (
            supplier.as_ref().map_or(input.cents, |price| price.amount),
            0,
            Value::Null,
        )
    };
    if input.pricing.is_some() && kind != "professional" {
        return Err(bad());
    }
    let (retail, floor, member) =
        service_pricing::configure(&db, &h, input.pricing.as_ref(), amount).await?;
    let price = service_pricing::member_price(&mut tx, user, retail, floor, member).await?;
    let amount = price.subtotal;
    if input.pricing.is_some() && (amount <= deposit || amount == 0) {
        return Err(bad());
    }
    let quantity = if kind == "manufacturing" {
        let quantity = supplier
            .as_ref()
            .map_or_else(|| requested_quantity.unwrap_or(1), |price| price.quantity);
        specification["quantity"] = json!(quantity);
        quantity
    } else {
        1
    };
    let geometry_snapshot = geometry.as_deref().map(parse).transpose()?;
    if (!input.components.is_empty() && kind != "manufacturing")
        || (input.components.is_empty() && input.assembly_unit_cents != 0)
    {
        return Err(bad());
    }
    let manufacturing_estimate = if !input.components.is_empty() {
        Some(estimate::assembly(
            &mut tx, project, version.ok_or(MISSING)?, quantity, &specification,
            &input.components, input.assembly_unit_cents,
        ).await?)
    } else if kind == "manufacturing" {
        if let Some((version, shape)) = version.zip(geometry_snapshot.as_ref()) {
            let shape = serde_json::from_value(shape.clone()).map_err(|_| UNAVAILABLE)?;
            match estimate::from_geometry(
                &mut tx,
                project,
                version,
                shape,
                &specification,
                specification.get("manufacturing_options"),
            )
            .await
            {
                Ok(estimate) => Some(json!(estimate)),
                Err(error)
                    if matches!(
                        error.0,
                        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
                    ) =>
                {
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        }
    } else {
        None
    };
    let record = json!({"title":title,"project":project,"kind":kind,"version":version,"quantity":quantity,"specification":specification,
        "geometry":geometry_snapshot,"approved_weight_g":approved_weight,"manufacturing_estimate":manufacturing_estimate,
        "quotation_basis":if supplier.is_some() {"partner_quotation"} else {"staff_quotation"},
        "amount_cents":amount,"currency":"CAD","fees":fees});
    let quote = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO studio_quotes(id,request_id,actor,snapshot,amount_cents,note,expires_at,deposit_cents,price_floor_cents)
         VALUES($1,$2,$3,$4::jsonb,$5,$6,least(now()+make_interval(days=>$7),coalesce($9,'infinity'::timestamptz)),$8,$10)",
    )
    .bind(quote)
    .bind(id)
    .bind(actor)
    .bind(encode(&record)?)
    .bind(amount)
    .bind(note)
    .bind(input.days)
    .bind(deposit)
    .bind(supplier.as_ref().map(|price|price.expires_at))
    .bind(floor)
    .execute(&mut *tx)
    .await?;
    if let Some((price, details)) = supplier.as_ref().zip(input.partner_price.as_ref()) {
        pricing::freeze(&mut tx, quote, details.approval, price).await?;
    }
    sqlx::query("UPDATE studio_service_requests SET state='quoted',version_id=$2 WHERE id=$1")
        .bind(id)
        .bind(version)
        .execute(&mut *tx)
        .await?;
    notify(
        &mut tx,
        user,
        project,
        "quotation",
        &format!("quote:{quote}"),
        "A new quotation is available in your Studio project.",
    )
    .await?;
    audit(
        &mut tx,
        actor,
        "studio.quotation",
        json!({"request":id,"quote":quote,"amount_cents":amount,"deposit_cents":deposit,"pricing":input.pricing,"floor_cents":floor}),
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"id":quote})))
}

async fn finance(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.finance").await?;
    let raw:String=sqlx::query_scalar(
        "SELECT jsonb_build_object('totals',coalesce((SELECT json_agg(a) FROM (
          SELECT provider,operation,status,count(*) AS requests,sum(quote_micros) AS reservation_micros,
             sum(accounted_micros) AS estimated_spend_micros,sum(input_tokens) AS input_tokens,sum(output_tokens) AS output_tokens
          FROM studio_usage WHERE created_at>now()-interval '30 days' GROUP BY provider,operation,status) a),'[]'),
          'usage',coalesce((SELECT json_agg(b) FROM (
          SELECT id,user_id,project_id,provider,operation,status,quote_micros,accounted_micros,provider_cost,provider_currency,
             provider_credits,input_tokens,output_tokens,created_at FROM studio_usage ORDER BY created_at DESC LIMIT 100) b),'[]'),
          'revenue',coalesce((SELECT sum(subtotal_cents) FROM commerce_orders
                 WHERE studio_quote_id IS NOT NULL AND status IN ('paid','fulfilled')),0))::text",
    ).fetch_one(&db).await?;
    Ok(private(parse(&raw)?))
}
#[derive(Deserialize)]
struct MaterialInput {
    name: String,
    #[serde(flatten)]
    fields: Value,
}
async fn material(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<MaterialInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let name = clean(&input.name, 80, false)?;
    let mut payload = input.fields;
    payload["name"] = json!(name);
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO studio_materials SELECT * FROM jsonb_populate_record(NULL::studio_materials,$1::jsonb)
         ON CONFLICT(name) DO UPDATE SET enabled=EXCLUDED.enabled,density_mg_per_cm3=EXCLUDED.density_mg_per_cm3,
            cents_per_kg=EXCLUDED.cents_per_kg,speed_mm3_per_minute=EXCLUDED.speed_mm3_per_minute,
            printer_cents_hour=EXCLUDED.printer_cents_hour,labor_cents=EXCLUDED.labor_cents,setup_cents=EXCLUDED.setup_cents,
            shell_microns=EXCLUDED.shell_microns,infill_percent=EXCLUDED.infill_percent,support_percent=EXCLUDED.support_percent,
            waste_percent=EXCLUDED.waste_percent,margin_basis_points=EXCLUDED.margin_basis_points,minimum_cents=EXCLUDED.minimum_cents,
            printer_width_mm=EXCLUDED.printer_width_mm,printer_height_mm=EXCLUDED.printer_height_mm,printer_depth_mm=EXCLUDED.printer_depth_mm",
    ).bind(encode(&payload)?).execute(&mut *tx).await.map_err(admin_input)?;
    audit(&mut tx, actor, "studio.material.configure", payload).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn professional(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Value>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE studio_professional_policy SET consultation_cents=v.consultation_cents,hourly_cents=v.hourly_cents,
         minimum_cents=v.minimum_cents,fixed_cents=v.fixed_cents,included_revisions=v.included_revisions,
         revision_cents=v.revision_cents,estimated_days=v.estimated_days
         FROM jsonb_populate_record(NULL::studio_professional_policy,$1::jsonb) v",
    ).bind(encode(&input)?).execute(&mut *tx).await.map_err(admin_input)?;
    audit(
        &mut tx,
        actor,
        "studio.professional.configure",
        json!({"setting":"service_pricing"}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Catalog {
    enabled: bool,
}
async fn catalog(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Catalog>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "catalog.manage").await?;
    let mut tx = db.begin().await?;
    let row=sqlx::query(
        "UPDATE catalog_customization_rules SET studio_enabled=$2,revision=revision+1 WHERE product_id=$1",
    ).bind(id).bind(input.enabled).execute(&mut *tx).await?;
    if row.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Save product customization rules first",
        ));
    }
    audit(
        &mut tx,
        actor,
        "studio.catalog.visibility",
        json!({"product":id,"enabled":input.enabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Digital {
    pricing: Option<service_pricing::Pricing>,
    enabled: bool,
    price_cents: i64,
    license: String,
    #[serde(default)]
    license_terms: String,
    max_downloads: i32,
    entitlement_days: i32,
}
async fn digital(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(version): Path<Uuid>,
    Json(input): Json<Digital>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    let mut tx = db.begin().await?;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT p.id FROM studio_projects p JOIN studio_versions v ON v.project_id=p.id
         WHERE v.id=$1 AND p.state<>'deleted' FOR UPDATE OF p",
    )
    .bind(version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let terms = clean(&input.license_terms, 4000, !input.enabled)?;
    let (price, floor, member) =
        service_pricing::configure(&db, &h, input.pricing.as_ref(), input.price_cents).await?;
    let inserted=sqlx::query(
        "INSERT INTO studio_digital_policies(version_id,enabled,price_cents,license,max_downloads,entitlement_days,license_terms,price_floor_cents,membership_discount)
         SELECT id,$2,$3,$4,$5,$6,$7,$8,$9 FROM studio_versions WHERE id=$1
          AND (NOT $2 OR (SELECT decision FROM studio_reviews WHERE version_id=$1 ORDER BY id DESC LIMIT 1)='approved')
         ON CONFLICT(version_id) DO UPDATE SET enabled=EXCLUDED.enabled,price_cents=EXCLUDED.price_cents,
            license=EXCLUDED.license,max_downloads=EXCLUDED.max_downloads,entitlement_days=EXCLUDED.entitlement_days,license_terms=EXCLUDED.license_terms,price_floor_cents=EXCLUDED.price_floor_cents,membership_discount=EXCLUDED.membership_discount",
    ).bind(version).bind(input.enabled).bind(price).bind(input.license)
        .bind(input.max_downloads).bind(input.entitlement_days).bind(terms).bind(floor).bind(member).execute(&mut *tx).await.map_err(admin_input)?;
    if inserted.rows_affected() != 1 {
        return Err(CHANGED);
    }
    audit(
        &mut tx,
        actor,
        "studio.digital.eligibility",
        json!({"version":version,"enabled":input.enabled,"pricing":input.pricing,"price_cents":price,"floor_cents":floor}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/studio/configuration",
            get(configuration).post(save_settings),
        )
        .route("/api/admin/studio/providers/{name}", post(save_provider))
        .route(
            "/api/admin/studio/providers/{name}/credential",
            post(credential),
        )
        .route("/api/admin/studio/providers/{name}/test", post(connection))
        .route(
            "/api/admin/studio/customers/{user}",
            get(allowance_detail).post(allowance),
        )
        .route("/api/admin/studio/customers/{user}/grants", post(grant))
        .route("/api/admin/studio/projects", get(queue))
        .route("/api/admin/studio/projects/{project}", get(project))
        .route(
            "/api/admin/studio/projects/{project}/message",
            post(message),
        )
        .route(
            "/api/admin/studio/projects/{project}/versions/{id}/review",
            post(review),
        )
        .route("/api/admin/studio/services/{id}/assign", post(assign))
        .route("/api/admin/studio/services/{id}/quote", post(quote))
        .route("/api/admin/studio/finance", get(finance))
        .route("/api/admin/studio/materials", post(material))
        .route("/api/admin/studio/professional-policy", post(professional))
        .route("/api/admin/studio/catalog/{id}", post(catalog))
        .route("/api/admin/studio/versions/{id}/digital", post(digital))
}

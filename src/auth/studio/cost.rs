use super::*;
use sqlx::FromRow;

#[derive(FromRow)]
pub(super) struct Provider {
    pub enabled: bool,
    pub model: String,
    pub timeout_seconds: i32,
    pub daily_micros: i64,
    pub monthly_micros: i64,
    pub customer_daily_micros: i64,
    pub reserve_micros: i64,
    pub credential_version: Option<i64>,
    pub input_micros_per_million: i64,
    pub output_micros_per_million: i64,
    pub text_enabled: bool,
    pub image_enabled: bool,
    pub multiview_enabled: bool,
    pub retopology_enabled: bool,
    pub texturing_enabled: bool,
    pub format_conversion_enabled: bool,
    pub smart_uv_enabled: bool,
    pub print_check_enabled: bool,
    pub print_repair_enabled: bool,
    pub mesh_segmentation_enabled: bool,
    pub mesh_completion_enabled: bool,
}

pub(super) async fn provider(db: &PgPool, name: &str) -> Result<Provider> {
    sqlx::query_as("SELECT * FROM studio_providers WHERE name=$1")
        .bind(name)
        .fetch_optional(db)
        .await?
        .ok_or(MISSING)
}

pub(in crate::auth) async fn policy_lock(tx: &mut Tx<'_>) -> Result<()> {
    sqlx::query("SELECT singleton FROM studio_settings FOR UPDATE")
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

pub(super) async fn permitted(tx: &mut Tx<'_>, user: Uuid) -> Result<()> {
    let ok: bool = sqlx::query_scalar(
        "SELECT s.enabled AND NOT coalesce((SELECT suspended FROM studio_customer_overrides WHERE user_id=$1),false)
         AND EXISTS(SELECT 1 FROM users WHERE id=$1 AND status='active' AND email_verified_at IS NOT NULL)
         FROM studio_settings s",
    ).bind(user).fetch_one(&mut **tx).await?;
    if !ok {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

pub(super) async fn reserve(
    tx: &mut Tx<'_>,
    name: &str,
    operation: &str,
    user: Uuid,
    project: Uuid,
    id: Uuid,
) -> Result<Provider> {
    let provider: Provider =
        sqlx::query_as("SELECT * FROM studio_providers WHERE name=$1 FOR UPDATE")
            .bind(name)
            .fetch_one(&mut **tx)
            .await?;
    let allowed = match operation {
        "text" => provider.text_enabled,
        "image" => provider.image_enabled,
        "multiview" => provider.multiview_enabled,
        "retopology" => provider.retopology_enabled,
        "texturing" => provider.texturing_enabled,
        "format_conversion" => provider.format_conversion_enabled,
        "smart_uv" => provider.smart_uv_enabled,
        "print_check" => provider.print_check_enabled,
        "print_repair" => provider.print_repair_enabled,
        "mesh_segmentation" => provider.mesh_segmentation_enabled,
        "mesh_completion" => provider.mesh_completion_enabled,
        _ => true,
    };
    let version = provider
        .credential_version
        .filter(|_| provider.enabled && allowed && credentials::configured())
        .ok_or(UNAVAILABLE)?;
    let hold = provider.reserve_micros;
    let override_budget: Option<i64> =
        sqlx::query_scalar("SELECT daily_micros FROM studio_customer_overrides WHERE user_id=$1")
            .bind(user)
            .fetch_optional(&mut **tx)
            .await?
            .flatten();
    let (day,month,customer_day): (i64,i64,i64) = sqlx::query_as(
        "SELECT coalesce(sum(estimate) FILTER (WHERE created_at>=date_trunc('day',now(),'UTC')),0)::bigint,
                coalesce(sum(estimate),0)::bigint,
                coalesce(sum(estimate) FILTER (WHERE user_id=$2 AND created_at>=date_trunc('day',now(),'UTC')),0)::bigint
         FROM (SELECT created_at,user_id,CASE WHEN status='accounted' THEN accounted_micros ELSE quote_micros END AS estimate
               FROM studio_usage WHERE provider=$1 AND status<>'released' AND created_at>=date_trunc('month',now(),'UTC')) usage",
    ).bind(name).bind(user).fetch_one(&mut **tx).await?;
    let user_limit = override_budget.map_or(provider.customer_daily_micros, |n| {
        n.min(provider.customer_daily_micros)
    });
    if hold <= 0
        || day.saturating_add(hold) > provider.daily_micros
        || month.saturating_add(hold) > provider.monthly_micros
        || customer_day.saturating_add(hold) > user_limit
    {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "The provider budget currently prevents this request",
        ));
    }
    let model = match operation {
        "retopology" => "v3.0",
        "texturing" => "v3.5-20260815",
        "format_conversion" => "v3",
        "smart_uv" | "print_check" | "print_repair" => "default",
        "mesh_segmentation" => processing::parts::SEGMENTATION_MODEL,
        "mesh_completion" => processing::parts::COMPLETION_MODEL,
        _ => &provider.model,
    };
    sqlx::query(
        "INSERT INTO studio_usage(id,user_id,project_id,provider,operation,model,credential_version,
           quote_micros,input_rate,output_rate) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    ).bind(id).bind(user).bind(project).bind(name).bind(operation).bind(model).bind(version)
        .bind(hold).bind(provider.input_micros_per_million).bind(provider.output_micros_per_million)
        .execute(&mut **tx).await?;
    Ok(provider)
}

pub(super) async fn settle(
    tx: &mut Tx<'_>,
    id: Uuid,
    state: &str,
    tokens: Option<provider::Tokens>,
    task: Option<&provider::Task>,
) -> Result<()> {
    let (input, output) = tokens.map_or((None, None), |t| {
        (Some(t.input_tokens), Some(t.output_tokens))
    });
    sqlx::query(
        "UPDATE studio_usage SET status=$2, settled_at=now(), input_tokens=$3, output_tokens=$4,
                accounted_micros=CASE WHEN $2='accounted' THEN
                    CASE WHEN $3::bigint IS NULL OR input_rate + output_rate = 0 THEN quote_micros
                         ELSE ceil(($3::numeric * input_rate + $4::numeric * output_rate)/1000000)::bigint END
                    WHEN $2='released' THEN 0 END,
                provider_credits=coalesce($5,provider_credits), provider_cost=coalesce($6,provider_cost),
                provider_currency=coalesce($7,provider_currency)
         WHERE id=$1 AND status IN ('reserved','uncertain')",
    ).bind(id).bind(state).bind(input).bind(output).bind(task.and_then(|t|t.credits.as_deref()))
        .bind(task.and_then(|t|t.cost.as_deref())).bind(task.and_then(|t|t.currency.as_deref()))
        .execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn allowance(tx: &mut Tx<'_>, user: Uuid) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT CASE WHEN p.expires_at <= now() THEN 0 ELSE greatest(0,p.free_allowance::bigint -
                (SELECT count(*) FROM studio_jobs j WHERE j.user_id=$1 AND j.uses_free_allowance
                   AND j.credit_state<>'released' AND (p.recurrence='once'
                      OR j.created_at>=date_trunc(nullif(p.recurrence,'once'),now(),'UTC')))) END,
                coalesce((SELECT sum(greatest(g.amount-(SELECT coalesce(sum(a.credit_units),0)
                    FROM studio_job_credit_allocations a JOIN studio_jobs j ON j.id=a.job_id
                    WHERE a.grant_id=g.id AND j.credit_state<>'released'),0))::bigint
                    FROM studio_credit_grants g WHERE g.user_id=$1 AND g.revoked_at IS NULL AND NOT membership_credit_dispute_held(g.id)
                    AND (g.expires_at IS NULL OR g.expires_at>now())),0)
         FROM studio_free_allowance_policy p WHERE p.user_id=$1",
    )
    .bind(user)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn allocate(
    tx: &mut Tx<'_>,
    user: Uuid,
    charged: i32,
) -> Result<Vec<(Uuid, i32)>> {
    if charged == 0 {
        return Ok(Vec::new());
    }
    let grants:Vec<(Uuid,i64)>=sqlx::query_as(
        "SELECT g.id,g.amount-(SELECT coalesce(sum(a.credit_units),0) FROM studio_job_credit_allocations a
          JOIN studio_jobs j ON j.id=a.job_id WHERE a.grant_id=g.id AND j.credit_state<>'released')
         FROM studio_credit_grants g WHERE g.user_id=$1 AND g.revoked_at IS NULL AND NOT membership_credit_dispute_held(g.id) AND (g.expires_at IS NULL OR g.expires_at>now())
         ORDER BY g.expires_at NULLS LAST,g.created_at,g.id"
    ).bind(user).fetch_all(&mut **tx).await?;
    let mut remaining = i64::from(charged);
    let mut entries = Vec::new();
    for (id, available) in grants {
        let take = available.max(0).min(remaining);
        if take > 0 {
            entries.push((id, take as i32));
            remaining -= take;
        }
        if remaining == 0 {
            return Ok(entries);
        }
    }
    Err(Error(
        StatusCode::PAYMENT_REQUIRED,
        "You do not have enough generation credits for this operation",
    ))
}

pub(super) async fn credit(
    tx: &mut Tx<'_>,
    job: Uuid,
    action: &str,
    actor: Option<Uuid>,
    reason: Option<&str>,
) -> Result<()> {
    let (next, before) = match action {
        "spend" => ("spent", "reserved"),
        "release" => ("released", "reserved"),
        _ => ("reserved", "reserved"),
    };
    let changed =
        sqlx::query("UPDATE studio_jobs SET credit_state=$2 WHERE id=$1 AND credit_state=$3")
            .bind(job)
            .bind(next)
            .bind(before)
            .execute(&mut **tx)
            .await?;
    if changed.rows_affected() == 1 {
        sqlx::query("INSERT INTO studio_credit_events(job_id,action,actor,reason) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(job).bind(action).bind(actor).bind(reason).execute(&mut **tx).await?;
        if action == "release" {
            let owner: Option<(Uuid, Uuid)> = sqlx::query_as(
                "SELECT user_id,project_id FROM studio_jobs j WHERE j.id=$1 AND
                 (j.uses_free_allowance OR EXISTS(SELECT 1 FROM studio_job_credit_allocations a WHERE a.job_id=j.id))",
            ).bind(job).fetch_optional(&mut **tx).await?;
            if let Some((user, project)) = owner {
                notify(
                    tx,
                    user,
                    project,
                    "credit_restored",
                    &format!("credit-restored:{job}"),
                    "The generation credits or free allowance reserved for this job were restored.",
                )
                .await?;
            }
        }
    }
    Ok(())
}

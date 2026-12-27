use super::*;

const POLICY: &str = "manufacturing.selection.manage";
pub(super) const OVERRIDE: &str = "manufacturing.selection.override";

#[derive(Deserialize, Serialize, FromRow)]
pub(super) struct Policy {
    pub(super) revision: i64,
    pub(super) mode: String,
    manufacturing_weight: i32,
    shipping_weight: i32,
    time_weight: i32,
    quality_weight: i32,
    reliability_weight: i32,
    priority_weight: i32,
}

impl Policy {
    fn weights(&self) -> [i32; 6] {
        [
            self.manufacturing_weight,
            self.shipping_weight,
            self.time_weight,
            self.quality_weight,
            self.reliability_weight,
            self.priority_weight,
        ]
    }
    fn validate(&self) -> Result<()> {
        let weights = self.weights();
        if !matches!(self.mode.as_str(), "manual" | "hybrid" | "automatic")
            || weights.iter().any(|n| !(0..=100).contains(n))
            || weights.iter().sum::<i32>() == 0
        {
            return Err(bad());
        }
        Ok(())
    }
}

#[derive(FromRow, Serialize)]
pub(super) struct Candidate {
    pub(super) response: Uuid,
    invitation: Uuid,
    partner: Uuid,
    name: String,
    manufacturing_cents: i64,
    shipping_cents: i64,
    turnaround_minutes: i64,
    good_quality: i64,
    rework: i64,
    on_time: i64,
    late: i64,
    priority: i32,
    score: i64,
}

fn comparative(values: impl Iterator<Item = i64>) -> (i64, i64) {
    values.fold((i64::MAX, 0), |(small, large), n| {
        (small.min(n), large.max(n))
    })
}
fn lower(value: i64, span: (i64, i64)) -> i64 {
    if span.1 == span.0 {
        10000
    } else {
        (span.1 - value) * 10000 / (span.1 - span.0)
    }
}
fn rate(positive: i64, negative: i64) -> i64 {
    // A neutral prior keeps one observation from dominating the selection.
    (positive + 1) * 10000 / (positive + negative + 2)
}
fn score(rows: &mut [Candidate], policy: &Policy) {
    let manufacturing = comparative(rows.iter().map(|r| r.manufacturing_cents));
    let shipping = comparative(rows.iter().map(|r| r.shipping_cents));
    let time = comparative(rows.iter().map(|r| r.turnaround_minutes));
    let weights = policy.weights();
    let denominator = i64::from(weights.iter().sum::<i32>());
    for candidate in &mut *rows {
        let metrics = [
            lower(candidate.manufacturing_cents, manufacturing),
            lower(candidate.shipping_cents, shipping),
            lower(candidate.turnaround_minutes, time),
            rate(candidate.good_quality, candidate.rework),
            rate(candidate.on_time, candidate.late),
            i64::from(candidate.priority),
        ];
        candidate.score = metrics
            .into_iter()
            .zip(weights)
            .map(|(metric, weight)| metric * i64::from(weight))
            .sum::<i64>()
            / denominator;
    }
    rows.sort_unstable_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.response.cmp(&b.response))
    });
}

pub(super) async fn policy(tx: &mut Tx<'_>) -> Result<Policy> {
    Ok(
        sqlx::query_as("SELECT * FROM manufacturing_selection_policy FOR SHARE")
            .fetch_one(&mut **tx)
            .await?,
    )
}

pub(super) async fn ranked(tx: &mut Tx<'_>, id: Uuid, policy: &Policy) -> Result<Vec<Candidate>> {
    let spec: String = sqlx::query_scalar(
        "SELECT specification::text FROM manufacturing_quote_requests
        WHERE id=$1 AND state='open' AND expires_at>now()",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(CLOSED)?;
    let spec: Specification = serde_json::from_str(&spec).map_err(|_| bad())?;
    let invites: Vec<Uuid> = sqlx::query_scalar(
        "SELECT offer_id FROM manufacturing_quote_invitations WHERE request_id=$1",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let eligible = staff_api::matched(tx, &spec, Some(&invites))
        .await?
        .into_iter()
        .map(|row| serde_json::from_value::<Uuid>(row["id"].clone()).map_err(|_| bad()))
        .collect::<Result<Vec<_>>>()?;
    let mut rows:Vec<Candidate>=sqlx::query_as("SELECT q.id AS response,i.id AS invitation,p.id AS partner,p.company AS name,
        q.total_cents-(q.terms->>'shipping_cents')::bigint AS manufacturing_cents,
        (q.terms->>'shipping_cents')::bigint AS shipping_cents,
        greatest(0,extract(epoch FROM (q.terms->>'completes_at')::timestamptz-now())/60)::bigint AS turnaround_minutes,
        p.priority,perf.good_quality,perf.rework,perf.on_time,perf.late,0::bigint AS score
        FROM manufacturing_quote_invitations i JOIN manufacturing_partners p ON p.id=i.partner_id
        JOIN LATERAL (SELECT * FROM manufacturing_quote_responses x WHERE x.invitation_id=i.id
                    ORDER BY revision DESC LIMIT 1) q ON true
        LEFT JOIN LATERAL (SELECT count(*) FILTER (WHERE category='quality') AS good_quality,
            count(*) FILTER (WHERE category='rework') AS rework,count(*) FILTER (WHERE category='on_time') AS on_time,
            count(*) FILTER (WHERE category='late') AS late
            FROM manufacturing_partner_performance WHERE partner_id=p.id AND created_at>=now()-interval '180 days') perf ON true
        WHERE i.request_id=$1 AND i.offer_id=ANY($2) AND i.declined_at IS NULL
          AND q.rejected_at IS NULL AND q.expires_at>now()")
        .bind(id).bind(eligible).fetch_all(&mut **tx).await?;
    score(&mut rows, policy);
    Ok(rows)
}

pub(super) async fn recommend(
    tx: &mut Tx<'_>,
    id: Uuid,
    actor: Uuid,
    policy: &Policy,
) -> Result<Vec<Candidate>> {
    let rows = ranked(tx, id, policy).await?;
    sqlx::query(
        "INSERT INTO manufacturing_selection_recommendations(request_id,response_id,actor,snapshot)
        VALUES($1,$2,$3,$4::jsonb)",
    )
    .bind(id)
    .bind(rows.first().map(|best| best.response))
    .bind(actor)
    .bind(json!({"policy":policy,"ranking":rows}).to_string())
    .execute(&mut **tx)
    .await?;
    Ok(rows)
}

pub(super) async fn refresh_automatic(tx: &mut Tx<'_>, request: Uuid, actor: Uuid) -> Result<()> {
    let current = policy(tx).await?;
    if current.mode == "automatic" {
        recommend(tx, request, actor, &current).await?;
    }
    Ok(())
}

async fn list_policy(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    Ok(delivery::private(json!(policy(&mut tx).await?)))
}

async fn update_policy(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Policy>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, POLICY).await?;
    input.validate()?;
    let mut tx = db.begin().await?;
    let changed=sqlx::query("UPDATE manufacturing_selection_policy SET revision=revision+1,mode=$1,
        manufacturing_weight=$2,shipping_weight=$3,time_weight=$4,quality_weight=$5,reliability_weight=$6,priority_weight=$7
        WHERE revision=$8").bind(input.mode).bind(input.manufacturing_weight).bind(input.shipping_weight)
        .bind(input.time_weight).bind(input.quality_weight).bind(input.reliability_weight).bind(input.priority_weight)
        .bind(input.revision).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Reload the updated selection policy",
        ));
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.selection.policy',
        jsonb_build_object('previous_revision',$2::bigint))").bind(actor).bind(input.revision).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn assess(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    let request: Uuid =
        sqlx::query_scalar("SELECT id FROM manufacturing_quote_requests WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    let policy = policy(&mut tx).await?;
    let ranking = recommend(&mut tx, request, actor, &policy).await?;
    tx.commit().await?;
    Ok(delivery::private(
        json!({"mode":policy.mode,"ranking":ranking}),
    ))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/selection-policy",
            get(list_policy).post(update_policy),
        )
        .route(
            "/api/admin/manufacturing/quotes/{id}/recommend",
            post(assess),
        )
}

use super::*;
use axum::extract::Path;
use serde::Serialize;

#[derive(FromRow)]
struct Job {
    id: i64,
    refund_id: Option<Uuid>,
    calculation_id: String,
    reference: String,
    gross_cents: i64,
    original_gross_cents: i64,
    original_tax_cents: i64,
    original_transaction: Option<String>,
    attempts: i32,
}

#[derive(Deserialize)]
struct TransactionResult {
    id: String,
    object: String,
    currency: String,
    livemode: bool,
    reference: String,
    #[serde(rename = "type")]
    kind: String,
    posted_at: i64,
    reversal: Option<Reversal>,
    line_items: Lines,
    shipping_cost: Option<Components>,
}

#[derive(Deserialize)]
struct Reversal {
    original_transaction: String,
}

#[derive(Deserialize)]
struct Lines {
    data: Vec<Components>,
    has_more: bool,
}

#[derive(Deserialize, Serialize)]
struct Components {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reversal: Option<LineReversal>,
    amount: i64,
    amount_tax: i64,
    tax_behavior: String,
}

#[derive(Deserialize, Serialize)]
struct LineReversal {
    original_line_item: String,
}

#[derive(Deserialize)]
struct SaleSnapshot {
    items: Vec<Components>,
    shipping: Option<Components>,
}

struct ScopedReversal {
    original_line: Option<String>,
    net: i64,
    tax: i64,
}

fn scoped_reversal(snapshot: Value, shipping: bool, net: i64, tax: i64) -> Result<ScopedReversal> {
    let snapshot: SaleSnapshot = serde_json::from_value(snapshot).map_err(|_| GATEWAY)?;
    let (line, original_line) = if shipping {
        (snapshot.shipping.as_ref().ok_or(GATEWAY)?, None)
    } else {
        let [line] = snapshot.items.as_slice() else {
            return Err(GATEWAY);
        };
        if line.reference.as_deref() != Some("catalog_delivery") {
            return Err(GATEWAY);
        }
        let id = line
            .id
            .as_ref()
            .filter(|id| valid_id(id, "tax_li_"))
            .ok_or(GATEWAY)?;
        (line, Some(id.clone()))
    };
    if line.tax_behavior != "exclusive"
        || !(0..=line.amount).contains(&net)
        || !(0..=line.amount_tax).contains(&tax)
        || (shipping && (line.amount, line.amount_tax) != (net, tax))
    {
        return Err(GATEWAY);
    }
    Ok(ScopedReversal {
        original_line,
        net: -net,
        tax: -tax,
    })
}

pub(super) async fn require_scoped_sale(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    shipping: bool,
    net: i64,
    tax: i64,
) -> Result<()> {
    let sale: Option<(Option<Value>, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT receipt.line_snapshot, o.subtotal_cents, o.tax_cents,
                (o.checkout_tax_evidence->>'shipping_tax_cents')::bigint
         FROM stripe_tax_jobs job JOIN commerce_orders o ON o.id=job.order_id
         LEFT JOIN stripe_tax_receipts receipt ON receipt.job_id=job.id
         WHERE job.order_id=$1 AND job.refund_id IS NULL",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((snapshot, subtotal, total_tax, shipping_tax)) = sale {
        let snapshot = snapshot.ok_or(Error(
            StatusCode::CONFLICT,
            "Wait for original Stripe Tax posting",
        ))?;
        let mismatch = || {
            Error(
                StatusCode::CONFLICT,
                "The refund does not match the original Stripe Tax allocation",
            )
        };
        if !shipping {
            let items = snapshot["items"].as_array().ok_or_else(mismatch)?;
            let [item] = items.as_slice() else {
                return Err(mismatch());
            };
            if item["amount"].as_i64() != Some(subtotal)
                || item["amount_tax"].as_i64() != shipping_tax.map(|tax| total_tax - tax)
                || shipping_tax.is_none()
            {
                return Err(mismatch());
            }
        }
        scoped_reversal(snapshot, shipping, net, tax).map_err(|_| mismatch())?;
    }
    Ok(())
}

async fn load_scoped_reversal(db: &PgPool, job: &Job) -> Result<Option<ScopedReversal>> {
    let entry: Option<(String, i64, Value)> = sqlx::query_as(
        "SELECT refund.allocation->>'kind',refund.allocated_tax_cents,sale_receipt.line_snapshot
         FROM stripe_tax_jobs reversal JOIN commerce_refunds refund ON refund.id=reversal.refund_id
         JOIN stripe_tax_jobs sale ON sale.order_id=reversal.order_id AND sale.refund_id IS NULL
         JOIN stripe_tax_receipts sale_receipt ON sale_receipt.job_id=sale.id
         WHERE reversal.id=$1 AND refund.allocation IS NOT NULL",
    )
    .bind(job.id)
    .fetch_optional(db)
    .await?;
    entry
        .map(|(kind, tax, snapshot)| {
            scoped_reversal(snapshot, kind == "shipping", job.gross_cents - tax, tax)
        })
        .transpose()
}

pub(in crate::auth) async fn queue_sale(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
) -> Result<()> {
    sqlx::query("INSERT INTO stripe_tax_jobs(order_id,calculation_id,reference,gross_cents,original_gross_cents,original_tax_cents)
        SELECT id,delivery_snapshot->>'stripe_tax_calculation','ravan-sale-'||id,total_cents,total_cents,tax_cents
        FROM commerce_orders WHERE id=$1 AND delivery_snapshot->>'stripe_tax_calculation' IS NOT NULL
        ON CONFLICT DO NOTHING").bind(order).execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn queue_refund(tx: &mut Transaction<'_, Postgres>, refund: Uuid) -> Result<()> {
    sqlx::query("INSERT INTO stripe_tax_jobs(order_id,refund_id,calculation_id,reference,gross_cents,original_gross_cents,original_tax_cents)
        SELECT j.order_id,r.id,j.calculation_id,'ravan-refund-'||r.id,r.amount_cents,j.original_gross_cents,j.original_tax_cents
        FROM commerce_refunds r JOIN stripe_tax_jobs j ON j.order_id=r.order_id AND j.refund_id IS NULL
        WHERE r.id=$1 AND r.status='succeeded' ON CONFLICT DO NOTHING")
        .bind(refund).execute(&mut **tx).await?;
    Ok(())
}

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|s| {
        !s.is_empty() && s.len() <= 180 && s.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

async fn submit(
    gateway: &stripe::Stripe,
    job: &Job,
    scoped: Option<&ScopedReversal>,
) -> Result<TransactionResult> {
    let mut form = reqwest::Url::parse("https://api.stripe.com").map_err(|_| GATEWAY)?;
    let endpoint = {
        let mut pairs = form.query_pairs_mut();
        pairs
            .append_pair("reference", &job.reference)
            .append_pair("expand[0]", "line_items");
        if let Some(original) = &job.original_transaction {
            pairs.append_pair("original_transaction", original);
            if let Some(scoped) = scoped {
                pairs.append_pair("mode", "partial");
                if let Some(line) = &scoped.original_line {
                    pairs
                        .append_pair("line_items[0][original_line_item]", line)
                        .append_pair("line_items[0][reference]", &job.reference)
                        .append_pair("line_items[0][amount]", &scoped.net.to_string())
                        .append_pair("line_items[0][amount_tax]", &scoped.tax.to_string());
                } else {
                    pairs
                        .append_pair("shipping_cost[amount]", &scoped.net.to_string())
                        .append_pair("shipping_cost[amount_tax]", &scoped.tax.to_string());
                }
            } else if job.gross_cents == job.original_gross_cents {
                pairs.append_pair("mode", "full");
            } else {
                pairs
                    .append_pair("mode", "partial")
                    .append_pair("flat_amount", &(-job.gross_cents).to_string());
            }
            "/tax/transactions/create_reversal"
        } else {
            if !valid_id(&job.calculation_id, "taxcalc_") {
                return Err(GATEWAY);
            }
            pairs.append_pair("calculation", &job.calculation_id);
            "/tax/transactions/create_from_calculation"
        }
    };
    stripe::decode(
        gateway
            .request(reqwest::Method::POST, endpoint)?
            .header("Idempotency-Key", &job.reference)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form.query().unwrap_or_default().to_owned()),
    )
    .await
}

fn validate(job: &Job, receipt: &TransactionResult) -> Result<(i64, i64, DateTime<Utc>)> {
    let reversal = job.refund_id.is_some();
    let provider_original = receipt
        .reversal
        .as_ref()
        .map(|v| v.original_transaction.as_str());
    if !valid_id(&receipt.id, "tax_")
        || receipt.object != "tax.transaction"
        || receipt.livemode != stripe::livemode()
        || receipt.currency != "cad"
        || receipt.reference != job.reference
        || receipt.kind != if reversal { "reversal" } else { "transaction" }
        || provider_original != job.original_transaction.as_deref()
        || receipt.line_items.has_more
    {
        return Err(GATEWAY);
    }
    let sign = if reversal { -1 } else { 1 };
    let mut net = 0i64;
    let mut tax = 0i64;
    for line in receipt
        .line_items
        .data
        .iter()
        .chain(receipt.shipping_cost.iter())
    {
        if line.tax_behavior != "exclusive"
            || line.amount.signum() * sign < 0
            || line.amount_tax.signum() * sign < 0
        {
            return Err(GATEWAY);
        }
        net = net.checked_add(line.amount).ok_or(GATEWAY)?;
        tax = tax.checked_add(line.amount_tax).ok_or(GATEWAY)?;
    }
    if net.checked_add(tax) != Some(job.gross_cents * sign)
        || (!reversal && tax != job.original_tax_cents)
        || (reversal
            && (tax.unsigned_abs() > job.original_tax_cents as u64
                || (job.gross_cents == job.original_gross_cents && tax != -job.original_tax_cents)))
    {
        return Err(GATEWAY);
    }
    Ok((
        net,
        tax,
        DateTime::from_timestamp(receipt.posted_at, 0).ok_or(GATEWAY)?,
    ))
}

async fn save(
    db: &PgPool,
    job: &Job,
    receipt: &TransactionResult,
    actor: Option<Uuid>,
) -> Result<()> {
    let (net, tax, posted) = validate(job, receipt)?;
    if let Some(scoped) = load_scoped_reversal(db, job).await? {
        let correct_component = if let Some(original_line) = &scoped.original_line {
            receipt.shipping_cost.is_none()
                && matches!(receipt.line_items.data.as_slice(), [line]
                    if line.reversal.as_ref().is_some_and(|r| &r.original_line_item == original_line))
        } else {
            receipt.line_items.data.is_empty() && receipt.shipping_cost.is_some()
        };
        if !correct_component || (net, tax) != (scoped.net, scoped.tax) {
            return Err(GATEWAY);
        }
    }
    let mut tx = db.begin().await?;
    sqlx::query(
        "SELECT o.id FROM commerce_orders o JOIN stripe_tax_jobs j ON j.order_id=o.id
         WHERE j.id=$1 FOR UPDATE OF o",
    )
    .bind(job.id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("SELECT id FROM stripe_tax_jobs WHERE id=$1 FOR UPDATE")
        .bind(job.id)
        .fetch_one(&mut *tx)
        .await?;
    let existing: Option<(String, i64, i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT provider_id,net_cents,tax_cents,posted_at FROM stripe_tax_receipts WHERE job_id=$1",
    )
    .bind(job.id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, saved_net, saved_tax, saved_date)) = existing {
        return if id == receipt.id && (saved_net, saved_tax, saved_date) == (net, tax, posted) {
            Ok(())
        } else {
            Err(CONFLICT)
        };
    }
    if job.refund_id.is_some() {
        let (prior_net,prior_tax):(i64,i64)=sqlx::query_as(
            "SELECT coalesce(sum(r.net_cents),0)::bigint,coalesce(sum(r.tax_cents),0)::bigint
             FROM stripe_tax_jobs j JOIN stripe_tax_receipts r ON r.job_id=j.id
             WHERE j.refund_id IS NOT NULL AND j.order_id=(SELECT order_id FROM stripe_tax_jobs WHERE id=$1)"
        ).bind(job.id).fetch_one(&mut *tx).await?;
        let net_reversed = prior_net.checked_add(net).ok_or(GATEWAY)?.unsigned_abs();
        let tax_reversed = prior_tax.checked_add(tax).ok_or(GATEWAY)?.unsigned_abs();
        if net_reversed > (job.original_gross_cents - job.original_tax_cents) as u64
            || tax_reversed > job.original_tax_cents as u64
        {
            return Err(GATEWAY);
        }
    }
    sqlx::query("INSERT INTO stripe_tax_receipts(job_id,provider_id,posted_at,net_cents,tax_cents,line_snapshot)
         VALUES($1,$2,$3,$4,$5,$6::jsonb)")
        .bind(job.id).bind(&receipt.id).bind(posted).bind(net).bind(tax)
        .bind(json!({"items":receipt.line_items.data,"shipping":receipt.shipping_cost}).to_string())
        .execute(&mut *tx).await?;
    sqlx::query("UPDATE stripe_tax_jobs SET state='posted' WHERE id=$1")
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
    if let Some(actor) = actor {
        sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.stripe_tax.reconcile',
           jsonb_build_object('job',$2::bigint,'tax_transaction',$3::text))")
            .bind(actor).bind(job.id).bind(&receipt.id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn claim(db: &PgPool) -> Result<Option<Job>> {
    sqlx::query("UPDATE stripe_tax_jobs SET state='review' WHERE state IN ('pending','retry') AND next_attempt_at<=now()
        AND first_attempt_at<=now()-interval '23 hours'").execute(db).await?;
    Ok(sqlx::query_as("WITH candidate AS (
        SELECT j.id FROM stripe_tax_jobs j WHERE j.state IN ('pending','retry') AND j.next_attempt_at<=now()
        AND NOT EXISTS(SELECT 1 FROM stripe_tax_jobs older WHERE older.order_id=j.order_id AND older.id<j.id AND older.state<>'posted')
        ORDER BY j.id LIMIT 1 FOR UPDATE SKIP LOCKED
      )
      UPDATE stripe_tax_jobs j SET state='retry',attempts=j.attempts+1,
        first_attempt_at=coalesce(j.first_attempt_at,now()),next_attempt_at=now()+interval '5 minutes'
      FROM candidate WHERE j.id=candidate.id
      RETURNING j.id,j.refund_id,j.calculation_id,j.reference,j.gross_cents,j.original_gross_cents,j.original_tax_cents,j.attempts,
        (SELECT r.provider_id FROM stripe_tax_jobs s JOIN stripe_tax_receipts r ON r.job_id=s.id
         WHERE s.order_id=j.order_id AND s.refund_id IS NULL AND j.refund_id IS NOT NULL) AS original_transaction")
        .fetch_optional(db).await?)
}

async fn run(db: &PgPool, gateway: &stripe::Stripe) -> Result<()> {
    for _ in 0..3 {
        let Some(job) = claim(db).await? else { break };
        let result = async {
            let scoped = load_scoped_reversal(db, &job).await?;
            let receipt = submit(gateway, &job, scoped.as_ref()).await?;
            save(db, &job, &receipt, None).await
        }
        .await;
        if result.is_err() && job.attempts >= 6 {
            sqlx::query(
                "UPDATE stripe_tax_jobs SET state='review' WHERE id=$1 AND state<>'posted'",
            )
            .bind(job.id)
            .execute(db)
            .await?;
        }
    }
    Ok(())
}

pub(in crate::auth) async fn process_due(db: &PgPool) -> Result<()> {
    if let Some(gateway) = stripe::Stripe::configured() {
        run(db, &gateway).await?;
    }
    Ok(())
}

async fn inspect(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "payments.reconcile").await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(row) ORDER BY row.id),'[]')::text FROM (
        SELECT j.id,j.reference,j.refund_id,j.state,j.gross_cents,j.attempts,r.provider_id,r.posted_at,r.net_cents,r.tax_cents
        FROM stripe_tax_jobs j LEFT JOIN stripe_tax_receipts r ON r.job_id=j.id WHERE j.order_id=$1
        ORDER BY j.id DESC LIMIT 100) row").bind(order).fetch_one(&db).await?;
    Ok(private(serde_json::from_str(&raw).map_err(|_| GATEWAY)?))
}

#[derive(Deserialize)]
struct Reconcile {
    provider_id: String,
}

async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, id)): Path<(Uuid, i64)>,
    Json(input): Json<Reconcile>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.reconcile").await?;
    if !valid_id(&input.provider_id, "tax_") {
        return Err(bad());
    }
    let job:Job=sqlx::query_as("SELECT j.id,j.refund_id,j.calculation_id,j.reference,j.gross_cents,
        j.original_gross_cents,j.original_tax_cents,j.attempts,
        (SELECT r.provider_id FROM stripe_tax_jobs s JOIN stripe_tax_receipts r ON r.job_id=s.id
         WHERE s.order_id=j.order_id AND s.refund_id IS NULL AND j.refund_id IS NOT NULL) AS original_transaction
        FROM stripe_tax_jobs j WHERE j.id=$1 AND j.order_id=$2
          AND NOT EXISTS(SELECT 1 FROM stripe_tax_jobs older WHERE older.order_id=j.order_id AND older.id<j.id AND older.state<>'posted')")
        .bind(id).bind(order).fetch_optional(&db).await?.ok_or(MISSING)?;
    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let path = format!(
        "/tax/transactions/{}?expand%5B0%5D=line_items",
        input.provider_id
    );
    let receipt: TransactionResult =
        stripe::decode(gateway.request(reqwest::Method::GET, &path)?).await?;
    if receipt.id != input.provider_id {
        return Err(GATEWAY);
    }
    save(&db, &job, &receipt, Some(actor)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/orders/{order}/stripe-tax", get(inspect))
        .route("/api/admin/orders/{order}/stripe-tax/{id}", post(reconcile))
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn paid_sale_and_partial_refunds_post_once_in_order(pool: PgPool) {
    let user = Uuid::new_v4();
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,'stripe-tax-fixture@example.test','unused','Fixture')")
        .bind(user).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
        subtotal_cents,shipping_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at,delivery_snapshot)
        VALUES($1,$2,$1,'bank_transfer','shipping','CAD',2300,923,419,3642,1,0,'','fixture',now()+interval '1 day',
        '{\"stripe_tax_calculation\":\"taxcalc_Fixture\"}')")
        .bind(order).bind(user).execute(&pool).await.unwrap();
    orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None)
        .await
        .unwrap();
    orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None)
        .await
        .unwrap();
    let refund = Uuid::new_v4();
    for _ in 0..2 {
        let input=serde_json::from_value(json!({"key":refund,"amount_cents":101,"reason":"fixture return","manual_returned":true})).unwrap();
        refunds::prepare_refund(&pool, order, user, input)
            .await
            .unwrap();
    }
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sale_calls = calls.clone();
    let refund_calls = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Box::leak(format!("http://{}", listener.local_addr().unwrap()).into_boxed_str());
    let mock=Router::new().route("/tax/transactions/create_from_calculation",post(move |h:HeaderMap,body:String| {
        let calls=sale_calls.clone();
        async move {
            assert_eq!(calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst),0);
            assert_eq!(h["idempotency-key"],format!("ravan-sale-{order}"));
            assert!(body.contains("calculation=taxcalc_Fixture"));
            Json(json!({"id":"tax_FixtureSale","object":"tax.transaction","currency":"cad","livemode":false,
                "type":"transaction","reference":format!("ravan-sale-{order}"),"posted_at":Utc::now().timestamp(),
                "reversal":null,"shipping_cost":{"amount":923,"amount_tax":120,"tax_behavior":"exclusive"},
                "line_items":{"has_more":false,"data":[{"amount":2300,"amount_tax":299,"tax_behavior":"exclusive"}]}}))
        }
    })).route("/tax/transactions/create_reversal",post(move |h:HeaderMap,body:String| {
        let calls=refund_calls.clone();
        async move {
            assert_eq!(calls.fetch_add(1,std::sync::atomic::Ordering::SeqCst),1);
            assert_eq!(h["idempotency-key"],format!("ravan-refund-{refund}"));
            assert!(body.contains("original_transaction=tax_FixtureSale"));
            assert!(body.contains("flat_amount=-101"));
            Json(json!({"id":"tax_FixtureReversal","object":"tax.transaction","currency":"cad","livemode":false,
                "type":"reversal","reference":format!("ravan-refund-{refund}"),"posted_at":Utc::now().timestamp(),
                "reversal":{"original_transaction":"tax_FixtureSale"},"shipping_cost":null,
                "line_items":{"has_more":false,"data":[{"amount":-89,"amount_tax":-12,"tax_behavior":"exclusive"}]}}))
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let gateway = stripe::Stripe::fixture(base);
    run(&pool, &gateway).await.unwrap();
    run(&pool, &gateway).await.unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let tax: Vec<i64> =
        sqlx::query_scalar("SELECT tax_cents FROM stripe_tax_receipts ORDER BY job_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(tax, vec![419, -12]);
    let attribution: (i64, Option<i64>) = sqlx::query_as(
        "SELECT amount_cents,tax_cents FROM commerce_order_refund_tax WHERE refund_id=$1",
    )
    .bind(refund)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attribution, (101, Some(12)));

    let mut competing = Vec::new();
    for provider_id in ["tax_CompetingA", "tax_CompetingB"] {
        let refund = Uuid::new_v4();
        let input = serde_json::from_value(json!({
            "key":refund,"amount_cents":500,"reason":"Concurrent reconciliation fixture","manual_returned":true
        })).unwrap();
        refunds::prepare_refund(&pool, order, user, input)
            .await
            .unwrap();
        let job: Job = sqlx::query_as(
            "SELECT j.id,j.refund_id,j.calculation_id,j.reference,j.gross_cents,
                j.original_gross_cents,j.original_tax_cents,j.attempts,'tax_FixtureSale' AS original_transaction
             FROM stripe_tax_jobs j WHERE j.refund_id=$1",
        ).bind(refund).fetch_one(&pool).await.unwrap();
        let receipt: TransactionResult = serde_json::from_value(json!({
            "id":provider_id,"object":"tax.transaction","currency":"cad","livemode":false,
            "type":"reversal","reference":job.reference,"posted_at":Utc::now().timestamp(),
            "reversal":{"original_transaction":"tax_FixtureSale"},"shipping_cost":null,
            "line_items":{"has_more":false,"data":[{"amount":-100,"amount_tax":-400,"tax_behavior":"exclusive"}]}
        })).unwrap();
        competing.push((job, receipt));
    }
    let (a, b) = tokio::join!(
        save(&pool, &competing[0].0, &competing[0].1, Some(user)),
        save(&pool, &competing[1].0, &competing[1].1, Some(user))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let posted = if a.is_ok() { 0 } else { 1 };
    let (job, receipt) = &competing[posted];
    save(&pool, job, receipt, Some(user)).await.unwrap();
    let (receipts, audits): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM stripe_tax_receipts),
                (SELECT count(*) FROM auth_audit_logs WHERE event='commerce.stripe_tax.reconcile')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((receipts, audits), (3, 1));
    assert!(
        sqlx::query("UPDATE stripe_tax_receipts SET tax_cents=0")
            .execute(&pool)
            .await
            .is_err()
    );
    server.abort();
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn scoped_refunds_reverse_only_the_selected_provider_component(pool: PgPool) {
    let user = Uuid::new_v4();
    let order = Uuid::new_v4();
    let line = Uuid::new_v4();
    let category = Uuid::new_v4();
    let product = Uuid::new_v4();
    sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Fixture')")
        .bind(category)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_products(id,category_id,name,description,slug,sku,price_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g)
                 VALUES($1,$2,'Fixture','','fixture','FIX',500,0,false,true,'PLA','Blue',120,55,80,105)")
        .bind(product).bind(category).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO users(id,email,password_hash,display_name)
                 VALUES($1,'tax-scope@example.test','unused','Fixture')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(r#"INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
        subtotal_cents,shipping_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,
        expires_at,delivery_snapshot,checkout_tax_evidence,status)
        VALUES($1,$2,$1,'bank_transfer','shipping','CAD',1000,200,156,1356,1,0,'','fixture',
        now()+interval '1 day','{"stripe_tax_calculation":"taxcalc_Scoped"}',
        '{"shipping_tax_cents":26}','paid')"#)
        .bind(order).bind(user).execute(&pool).await.unwrap();
    sqlx::query(r#"INSERT INTO commerce_order_lines(id,order_id,product_id,origin,quantity,unit_cents,stock_reserved,specification,checkout_tax_evidence)
                 VALUES($1,$2,$3,'catalog_product',2,500,false,'{}','[{"amount_cents":130}]')"#)
        .bind(line).bind(order).bind(product).execute(&pool).await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    queue_sale(&mut tx, order).await.unwrap();
    tx.commit().await.unwrap();
    let sale = claim(&pool).await.unwrap().unwrap();
    let receipt = serde_json::from_value(json!({
        "id":"tax_ScopedSale","object":"tax.transaction","currency":"cad","livemode":false,
        "type":"transaction","reference":sale.reference,"posted_at":Utc::now().timestamp(),
        "reversal":null,"shipping_cost":{"amount":200,"amount_tax":26,"tax_behavior":"exclusive"},
        "line_items":{"has_more":false,"data":[{"id":"tax_li_ScopedItem","reference":"catalog_delivery",
             "amount":1000,"amount_tax":130,"tax_behavior":"exclusive"}]}
    })).unwrap();
    save(&pool, &sale, &receipt, None).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Box::leak(format!("http://{}", listener.local_addr().unwrap()).into_boxed_str());
    let mock = Router::new().route(
        "/tax/transactions/create_reversal",
        post(|body: String| async move {
            let fields: std::collections::HashMap<_, _> =
                reqwest::Url::parse(&format!("http://fixture.test/?{body}"))
                    .unwrap()
                    .query_pairs()
                    .into_owned()
                    .collect();
            assert_eq!(fields["mode"], "partial");
            assert_eq!(fields["original_transaction"], "tax_ScopedSale");
            assert!(!fields.contains_key("flat_amount"));
            let (id, items, shipping) = if fields.contains_key("shipping_cost[amount]") {
                assert_eq!(fields["shipping_cost[amount]"], "-200");
                assert_eq!(fields["shipping_cost[amount_tax]"], "-26");
                (
                    "tax_ScopedShipping",
                    json!([]),
                    json!({"amount":-200,"amount_tax":-26,"tax_behavior":"exclusive"}),
                )
            } else {
                assert_eq!(
                    fields["line_items[0][original_line_item]"],
                    "tax_li_ScopedItem"
                );
                assert_eq!(fields["line_items[0][amount]"], "-500");
                assert_eq!(fields["line_items[0][amount_tax]"], "-65");
                (
                    "tax_ScopedLine",
                    json!([{"amount":-500,"amount_tax":-65,"tax_behavior":"exclusive",
                "reversal":{"original_line_item":"tax_li_ScopedItem"}}]),
                    Value::Null,
                )
            };
            Json(
                json!({"id":id,"object":"tax.transaction","currency":"cad","livemode":false,
            "type":"reversal","reference":fields["reference"],"posted_at":Utc::now().timestamp(),
            "reversal":{"original_transaction":"tax_ScopedSale"},"shipping_cost":shipping,
            "line_items":{"has_more":false,"data":items}}),
            )
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let gateway = stripe::Stripe::fixture(base);
    for (allocation, gross, tax) in [
        (json!({"kind":"line","line_id":line,"quantity":1}), 565, -65),
        (json!({"kind":"shipping"}), 226, -26),
    ] {
        let refund = Uuid::new_v4();
        let input = serde_json::from_value(json!({"key":refund,"amount_cents":gross,
            "reason":"Fixture scoped return","manual_returned":true,"allocation":allocation}))
        .unwrap();
        refunds::prepare_refund(&pool, order, user, input)
            .await
            .unwrap();
        run(&pool, &gateway).await.unwrap();
        let posted: i64 = sqlx::query_scalar(
            "SELECT receipt.tax_cents FROM stripe_tax_receipts receipt
             JOIN stripe_tax_jobs job ON job.id=receipt.job_id WHERE job.refund_id=$1",
        )
        .bind(refund)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(posted, tax);
    }
    server.abort();
}

use super::*;

const UNSUPPORTED_PAYMENT: Error = Error(
    StatusCode::CONFLICT,
    "Refunds require verified CAD Stripe payment intents allocated exclusively to this invoice",
);

#[derive(FromRow)]
struct Invoice {
    paid_cents: i32,
    stripe_customer: Option<String>,
}

#[derive(Deserialize)]
struct List<T> {
    data: Vec<T>,
    has_more: bool,
}

#[derive(Deserialize)]
struct StripeRefund {
    id: String,
    payment_intent: String,
    currency: String,
    status: String,
    amount: i32,
    created: i64,
    #[serde(default)]
    metadata: Value,
}

struct Payment {
    intent: String,
    paid_cents: i32,
    refunds: Vec<StripeRefund>,
}

async fn remote_payments(
    gateway: &stripe::Stripe,
    invoice_id: &str,
    invoice: &Invoice,
) -> Result<Vec<Payment>> {
    if !provider_id(invoice_id, "in_") {
        return Err(bad());
    }
    let route = format!("/invoice_payments?invoice={invoice_id}&status=paid&limit=100");
    let records: List<Value> = stripe::decode(gateway.request(Method::GET, &route)?).await?;
    if records.data.is_empty() {
        return Err(GATEWAY);
    }
    if records.has_more || invoice.stripe_customer.is_none() {
        return Err(UNSUPPORTED_PAYMENT);
    }

    let mut payments = Vec::with_capacity(records.data.len());
    let mut seen = std::collections::HashSet::new();
    for record in &records.data {
        let paid_cents = record["amount_paid"]
            .as_i64()
            .and_then(|amount| i32::try_from(amount).ok())
            .filter(|amount| *amount > 0)
            .ok_or(UNSUPPORTED_PAYMENT)?;
        if record["invoice"] != invoice_id
            || record["livemode"] != stripe::livemode()
            || record["status"] != "paid"
            || record["currency"] != "cad"
            || record["payment"]["type"] != "payment_intent"
        {
            return Err(UNSUPPORTED_PAYMENT);
        }
        let intent = string(record, "/payment/payment_intent")?;
        if !stripe::intent_id(intent) || !seen.insert(intent) {
            return Err(GATEWAY);
        }
        let captured: Value =
            stripe::decode(gateway.request(Method::GET, &format!("/payment_intents/{intent}"))?)
                .await?;
        if captured["livemode"] != stripe::livemode()
            || captured["id"] != intent
            || captured["currency"] != "cad"
            || captured["status"] != "succeeded"
            || captured["amount_received"] != paid_cents
            || captured["customer"].as_str() != invoice.stripe_customer.as_deref()
        {
            return Err(UNSUPPORTED_PAYMENT);
        }
        let refunds = remote_refunds(gateway, intent).await?;
        payments.push(Payment {
            intent: intent.to_owned(),
            paid_cents,
            refunds,
        });
    }
    if payments
        .iter()
        .map(|payment| i64::from(payment.paid_cents))
        .sum::<i64>()
        != i64::from(invoice.paid_cents)
    {
        return Err(UNSUPPORTED_PAYMENT);
    }
    payments.sort_unstable_by(|a, b| a.intent.cmp(&b.intent));
    Ok(payments)
}

async fn remote_refunds(gateway: &stripe::Stripe, intent: &str) -> Result<Vec<StripeRefund>> {
    let base = format!("/refunds?payment_intent={intent}&limit=100");
    let mut cursor = String::new();
    let mut result = Vec::new();
    loop {
        let route = format!("{base}{cursor}");
        let page: List<StripeRefund> =
            stripe::decode(gateway.request(Method::GET, &route)?).await?;
        if page.has_more {
            let last = page.data.last().ok_or(GATEWAY)?;
            if !super::super::refunds::refund_id(&last.id) || result.len() >= 10_000 {
                return Err(GATEWAY);
            }
            let next = format!("&starting_after={}", last.id);
            if cursor == next {
                return Err(GATEWAY);
            }
            cursor = next;
        }
        result.extend(page.data);
        if !page.has_more {
            return Ok(result);
        }
    }
}

async fn invoice_totals(tx: &mut Transaction<'_, Postgres>, invoice: &str) -> Result<(i32, i32)> {
    studio::cost::policy_lock(tx).await?;
    sqlx::query_as(
        "SELECT paid_cents,refunded_cents FROM membership_subscription_invoices
         WHERE invoice_id=$1 FOR UPDATE",
    )
    .bind(invoice)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

async fn record_refund(
    tx: &mut Transaction<'_, Postgres>,
    invoice: &str,
    intent: &str,
    refund: StripeRefund,
) -> Result<()> {
    let created = DateTime::from_timestamp(refund.created, 0).ok_or(GATEWAY)?;
    if refund.amount <= 0
        || refund.currency != "cad"
        || refund.payment_intent != intent
        || !super::super::refunds::refund_id(&refund.id)
        || !matches!(
            refund.status.as_str(),
            "pending" | "requires_action" | "succeeded" | "failed" | "canceled"
        )
    {
        return Err(GATEWAY);
    }

    if let Some(key) = refund.metadata["ravan_membership_refund"].as_str() {
        let key = Uuid::parse_str(key).map_err(|_| GATEWAY)?;
        let updated = sqlx::query(
            "UPDATE membership_subscription_refund_requests SET stripe_refund=$5,
             status=CASE WHEN status IN ('succeeded','failed','canceled') THEN status ELSE $6 END
             WHERE id=$1 AND invoice_id=$2 AND stripe_payment_intent=$3 AND amount_cents=$4
               AND (stripe_refund IS NULL OR stripe_refund=$5)",
        )
        .bind(key)
        .bind(invoice)
        .bind(intent)
        .bind(refund.amount)
        .bind(&refund.id)
        .bind(&refund.status)
        .execute(&mut **tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(GATEWAY);
        }
    }

    if refund.status == "succeeded" {
        let result = sqlx::query(
            "INSERT INTO membership_subscription_refunds(stripe_refund,invoice_id,stripe_payment_intent,amount_cents,created_at)
             VALUES($1,$2,$3,$4,$5) ON CONFLICT(stripe_refund) DO UPDATE SET stripe_refund=excluded.stripe_refund
             WHERE membership_subscription_refunds.invoice_id=excluded.invoice_id
               AND membership_subscription_refunds.stripe_payment_intent=excluded.stripe_payment_intent
               AND membership_subscription_refunds.amount_cents=excluded.amount_cents
               AND membership_subscription_refunds.created_at=excluded.created_at",
        )
        .bind(refund.id).bind(invoice).bind(intent).bind(refund.amount).bind(created)
        .execute(&mut **tx).await?;
        if result.rows_affected() != 1 {
            return Err(GATEWAY);
        }
    }
    Ok(())
}

async fn settle(
    tx: &mut Transaction<'_, Postgres>,
    invoice: &str,
    (paid, previous): (i32, i32),
    actor: Option<Uuid>,
) -> Result<()> {
    let (total, overallocated): (i64, bool) = sqlx::query_as(
        "SELECT coalesce(sum(amount),0)::bigint,coalesce(bool_or(amount>paid_cents),false)
         FROM (
             SELECT p.paid_cents,coalesce(sum(r.amount_cents),0) AS amount
             FROM membership_subscription_payments p
             LEFT JOIN membership_subscription_refunds r
               ON r.invoice_id=p.invoice_id AND r.stripe_payment_intent=p.stripe_payment_intent
             WHERE p.invoice_id=$1 GROUP BY p.stripe_payment_intent,p.paid_cents
         ) a",
    )
    .bind(invoice)
    .fetch_one(&mut **tx)
    .await?;
    if overallocated || total > i64::from(paid) || total < i64::from(previous) {
        return Err(GATEWAY);
    }
    let refunded = i32::try_from(total).map_err(|_| GATEWAY)?;
    if refunded == previous {
        return Ok(());
    }
    sqlx::query(
        "UPDATE membership_subscription_invoices SET refunded_cents=$2 WHERE invoice_id=$1",
    )
    .bind(invoice)
    .bind(refunded)
    .execute(&mut **tx)
    .await?;
    if refunded == paid {
        sqlx::query("UPDATE studio_credit_grants g SET revoked_at=now()
            FROM membership_monthly_grants mg WHERE mg.stripe_invoice=$1 AND mg.grant_id=g.id AND g.revoked_at IS NULL")
            .bind(invoice).execute(&mut **tx).await?;
        promotions::membership_refunded(tx, invoice).await?;
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details)
        VALUES($1,'membership.refunds.reconciled',jsonb_build_object('invoice',$2::text,'refunded_cents',$3::int))")
        .bind(actor).bind(invoice).bind(refunded).execute(&mut **tx).await?;
    Ok(())
}

async fn apply(
    db: &PgPool,
    invoice: &str,
    payments: Vec<Payment>,
    actor: Option<Uuid>,
) -> Result<()> {
    let mut tx = db.begin().await?;
    let totals = invoice_totals(&mut tx, invoice).await?;
    if payments
        .iter()
        .map(|p| i64::from(p.paid_cents))
        .sum::<i64>()
        != i64::from(totals.0)
    {
        return Err(GATEWAY);
    }
    for payment in &payments {
        let bound = sqlx::query(
            "INSERT INTO membership_subscription_payments(stripe_payment_intent,invoice_id,paid_cents)
             VALUES($1,$2,$3) ON CONFLICT(stripe_payment_intent) DO UPDATE SET stripe_payment_intent=excluded.stripe_payment_intent
             WHERE membership_subscription_payments.invoice_id=excluded.invoice_id
               AND membership_subscription_payments.paid_cents=excluded.paid_cents",
        )
        .bind(&payment.intent).bind(invoice).bind(payment.paid_cents)
        .execute(&mut *tx).await?;
        if bound.rows_affected() != 1 {
            return Err(GATEWAY);
        }
    }
    let allocated: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(paid_cents),0) FROM membership_subscription_payments WHERE invoice_id=$1",
    )
    .bind(invoice).fetch_one(&mut *tx).await?;
    if allocated != i64::from(totals.0) {
        return Err(GATEWAY);
    }
    for payment in payments {
        for refund in payment.refunds {
            record_refund(&mut tx, invoice, &payment.intent, refund).await?;
        }
    }
    settle(&mut tx, invoice, totals, actor).await?;
    tx.commit().await?;
    Ok(())
}

pub(in crate::auth::payments) async fn on_refund_event(db: &PgPool, object: &Value) -> Result<()> {
    let Some(intent) = object["payment_intent"]
        .as_str()
        .filter(|id| stripe::intent_id(id))
    else {
        return Ok(());
    };
    let invoice: Option<String> = sqlx::query_scalar(
        "SELECT invoice_id FROM membership_subscription_payments WHERE stripe_payment_intent=$1",
    )
    .bind(intent)
    .fetch_optional(db)
    .await?;
    let Some(invoice) = invoice else {
        return Ok(());
    };
    let refund = if object
        .pointer("/metadata/ravan_membership_refund")
        .is_some()
    {
        let id = string(object, "/id")?;
        if !super::super::refunds::refund_id(id) {
            return Err(GATEWAY);
        }
        let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
        stripe::decode(gateway.request(Method::GET, &format!("/refunds/{id}"))?).await?
    } else {
        serde_json::from_value(object.clone()).map_err(|_| GATEWAY)?
    };
    apply_event(db, &invoice, intent, refund).await
}

async fn apply_event(db: &PgPool, invoice: &str, intent: &str, refund: StripeRefund) -> Result<()> {
    let mut tx = db.begin().await?;
    let totals = invoice_totals(&mut tx, invoice).await?;
    record_refund(&mut tx, invoice, intent, refund).await?;
    settle(&mut tx, invoice, totals, None).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn sync_paid(
    db: &PgPool,
    gateway: &stripe::Stripe,
    subscription: Uuid,
    invoice_id: &str,
) -> Result<()> {
    let invoice: Option<Invoice> = sqlx::query_as(
        "SELECT i.paid_cents,s.stripe_customer FROM membership_subscription_invoices i
         JOIN membership_subscriptions s ON s.id=i.subscription_id
         WHERE i.invoice_id=$1 AND s.id=$2 AND i.paid_cents>0",
    )
    .bind(invoice_id)
    .bind(subscription)
    .fetch_optional(db)
    .await?;
    if let Some(invoice) = invoice {
        match remote_payments(gateway, invoice_id, &invoice).await {
            Ok(payments) => apply(db, invoice_id, payments, None).await?,
            Err(Error(StatusCode::CONFLICT, _)) => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

async fn history(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "payments.reconcile").await?;
    let can_refund = staff::permission(&db, &h, "payments.refund").await.is_ok();
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(i) ORDER BY starts_at DESC, invoice_id),'[]')::text FROM (
            SELECT i.invoice_id,i.starts_at,i.ends_at,i.billing_interval,i.paid_cents,i.refunded_cents,
              (SELECT coalesce(jsonb_agg(to_jsonb(d) ORDER BY d.provider_created_at DESC,d.dispute_id),'[]')
               FROM stripe_subscription_disputes d WHERE d.invoice_id=i.invoice_id) AS disputes,
              (SELECT coalesce(jsonb_agg(jsonb_build_object('id',r.stripe_refund,'amount_cents',r.amount_cents,
                  'at',r.created_at) ORDER BY r.created_at,r.stripe_refund),'[]')
               FROM membership_subscription_refunds r WHERE r.invoice_id=i.invoice_id) AS refunds,
              (SELECT coalesce(jsonb_agg(jsonb_build_object('payment_intent',p.stripe_payment_intent,
                    'paid_cents',p.paid_cents,'refunded_cents',
                    (SELECT coalesce(sum(r.amount_cents),0) FROM membership_subscription_refunds r
                     WHERE r.invoice_id=p.invoice_id AND r.stripe_payment_intent=p.stripe_payment_intent),
                    'dispute_held', EXISTS (SELECT 1 FROM stripe_subscription_disputes d
                          WHERE d.payment_intent=p.stripe_payment_intent
                          AND d.status NOT IN ('won','warning_closed','prevented')),
                    'active_request',(SELECT jsonb_build_object('id',q.id,'amount_cents',q.amount_cents,'reason',q.reason,
                        'status',q.status) FROM membership_subscription_refund_requests q
                        WHERE q.invoice_id=p.invoice_id AND q.stripe_payment_intent=p.stripe_payment_intent
                          AND q.status IN ('requested','pending','requires_action') LIMIT 1))
                    ORDER BY p.stripe_payment_intent),'[]')
               FROM membership_subscription_payments p WHERE p.invoice_id=i.invoice_id AND $2) AS payments
            FROM membership_subscription_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
            WHERE s.user_id=$1 ORDER BY starts_at DESC,invoice_id LIMIT 100
        ) i",
    )
    .bind(user)
    .bind(can_refund)
    .fetch_one(&db)
    .await?;
    Ok(private(delivery::decode(&raw)?))
}

async fn reconcile(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((user, invoice_id)): Path<(Uuid, String)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.reconcile").await?;
    if !provider_id(&invoice_id, "in_") {
        return Err(bad());
    }
    let invoice = customer_invoice(&db, user, &invoice_id).await?;
    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let payments = remote_payments(&gateway, &invoice_id, &invoice).await?;
    apply(&db, &invoice_id, payments, Some(actor)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RefundInput {
    key: Uuid,
    payment_intent: String,
    amount_cents: i32,
    reason: String,
    password: String,
}

#[derive(FromRow)]
struct RefundRequest {
    amount_cents: i32,
    status: String,
    stripe_refund: Option<String>,
    requested_at: DateTime<Utc>,
}

const REFUND_CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "The payment has insufficient refundable funds or a refund awaiting reconciliation",
);

async fn reserve_refund(
    db: &PgPool,
    invoice: &str,
    actor: Uuid,
    input: &RefundInput,
    external_pending: i64,
) -> Result<RefundRequest> {
    let mut tx = db.begin().await?;
    invoice_totals(&mut tx, invoice).await?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM stripe_subscription_disputes
         WHERE invoice_id=$1 AND payment_intent=$2 AND status NOT IN ('won','warning_closed','prevented'))",
    )
    .bind(invoice)
    .bind(&input.payment_intent)
    .fetch_one(&mut *tx)
    .await?
    {
        return Err(REFUND_CONFLICT);
    }
    let existing = sqlx::query_as(
        "SELECT amount_cents,status,stripe_refund,requested_at
         FROM membership_subscription_refund_requests
         WHERE id=$1 AND invoice_id=$2 AND stripe_payment_intent=$3 AND amount_cents=$4 AND reason=$5",
    )
    .bind(input.key).bind(invoice).bind(&input.payment_intent).bind(input.amount_cents)
    .bind(input.reason.trim()).fetch_optional(&mut *tx).await?;
    if let Some(request) = existing {
        tx.commit().await?;
        return Ok(request);
    }
    let (paid, refunded, awaiting): (i32, i64, bool) = sqlx::query_as(
        "SELECT p.paid_cents,
            (SELECT coalesce(sum(r.amount_cents),0) FROM membership_subscription_refunds r
             WHERE r.invoice_id=p.invoice_id AND r.stripe_payment_intent=p.stripe_payment_intent),
            EXISTS(SELECT 1 FROM membership_subscription_refund_requests r
             WHERE r.invoice_id=p.invoice_id AND r.stripe_payment_intent=p.stripe_payment_intent
                AND r.status IN ('requested','pending','requires_action'))
         FROM membership_subscription_payments p WHERE p.invoice_id=$1 AND p.stripe_payment_intent=$2",
    )
    .bind(invoice).bind(&input.payment_intent).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if awaiting || refunded + external_pending + i64::from(input.amount_cents) > i64::from(paid) {
        return Err(REFUND_CONFLICT);
    }
    let request = sqlx::query_as(
        "INSERT INTO membership_subscription_refund_requests(id,invoice_id,stripe_payment_intent,amount_cents,actor,reason)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(id) DO NOTHING
         RETURNING amount_cents,status,stripe_refund,requested_at",
    )
    .bind(input.key).bind(invoice).bind(&input.payment_intent).bind(input.amount_cents)
    .bind(actor).bind(input.reason.trim()).fetch_optional(&mut *tx).await?.ok_or(REFUND_CONFLICT)?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details)
        VALUES($1,'membership.refund.requested',jsonb_build_object('invoice',$2::text,'request',$3::uuid,'amount_cents',$4::int))")
        .bind(actor).bind(invoice).bind(input.key).bind(input.amount_cents).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(request)
}

async fn send_refund(
    db: &PgPool,
    gateway: &stripe::Stripe,
    invoice: &str,
    input: &RefundInput,
    request: RefundRequest,
) -> Result<()> {
    if matches!(request.status.as_str(), "succeeded" | "failed" | "canceled") {
        return Ok(());
    }
    let refund: StripeRefund = if let Some(id) = request.stripe_refund {
        stripe::decode(gateway.request(Method::GET, &format!("/refunds/{id}"))?).await?
    } else {
        if request.requested_at + chrono::Duration::hours(23) <= Utc::now() {
            return Err(REFUND_CONFLICT);
        }
        let request_key = input.key.to_string();
        let amount = request.amount_cents.to_string();
        stripe::decode(form(
            gateway.request(Method::POST, "/refunds")?.header(
                "Idempotency-Key",
                format!("ravan-membership-refund-{request_key}"),
            ),
            &[
                ("payment_intent", &input.payment_intent),
                ("amount", &amount),
                ("metadata[ravan_membership_refund]", &request_key),
            ],
        )?)
        .await?
    };
    if refund.metadata["ravan_membership_refund"]
        .as_str()
        .and_then(|key| Uuid::parse_str(key).ok())
        != Some(input.key)
    {
        return Err(GATEWAY);
    }
    apply_event(db, invoice, &input.payment_intent, refund).await
}

async fn initiate(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((user, invoice_id)): Path<(Uuid, String)>,
    Json(mut input): Json<RefundInput>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "payments.refund").await?;
    if !provider_id(&invoice_id, "in_")
        || !stripe::intent_id(&input.payment_intent)
        || input.amount_cents <= 0
        || !(1..=300).contains(&input.reason.trim().chars().count())
        || input.password.is_empty()
        || input.password.len() > 1024
    {
        return Err(bad());
    }
    limit(&db, &format!("membership-refund:{actor}")).await?;
    let password: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(actor)
        .fetch_one(&db)
        .await?;
    if !verify(std::mem::take(&mut input.password), password).await {
        return Err(denied());
    }

    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let invoice = customer_invoice(&db, user, &invoice_id).await?;
    let payments = remote_payments(&gateway, &invoice_id, &invoice).await?;
    let payment = payments
        .iter()
        .find(|payment| payment.intent == input.payment_intent)
        .ok_or(MISSING)?;
    let external_pending = payment
        .refunds
        .iter()
        .filter(|refund| {
            matches!(refund.status.as_str(), "pending" | "requires_action")
                && refund.metadata["ravan_membership_refund"].is_null()
        })
        .map(|refund| i64::from(refund.amount))
        .sum();
    apply(&db, &invoice_id, payments, Some(actor)).await?;
    let request = reserve_refund(&db, &invoice_id, actor, &input, external_pending).await?;
    send_refund(&db, &gateway, &invoice_id, &input, request).await?;
    let status: String = sqlx::query_scalar(
        "SELECT status FROM membership_subscription_refund_requests WHERE id=$1",
    )
    .bind(input.key)
    .fetch_one(&db)
    .await?;
    Ok(private(json!({ "status": status })))
}

async fn customer_invoice(db: &PgPool, user: Uuid, invoice_id: &str) -> Result<Invoice> {
    let invoice: Invoice = sqlx::query_as(
        "SELECT i.paid_cents,s.stripe_customer FROM membership_subscription_invoices i
         JOIN membership_subscriptions s ON s.id=i.subscription_id WHERE i.invoice_id=$1 AND s.user_id=$2",
    )
    .bind(invoice_id).bind(user).fetch_optional(db).await?.ok_or(MISSING)?;
    if invoice.paid_cents == 0 {
        return Err(UNSUPPORTED_PAYMENT);
    }
    Ok(invoice)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/membership/subscriptions/{user}/invoices",
            get(history),
        )
        .route(
            "/api/admin/membership/subscriptions/{user}/invoices/{invoice}/refunds",
            post(initiate),
        )
        .route(
            "/api/admin/membership/subscriptions/{user}/invoices/{invoice}/reconcile",
            post(reconcile),
        )
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn partial_and_full_refunds_reconcile_once_and_only_revoke_invoice_grants(db: PgPool) {
    let user = Uuid::new_v4();
    let subscription = Uuid::new_v4();
    let tier = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users(id,email,password_hash,display_name)
        VALUES($1,'refund-subscription@example.test','unused','Fixture')",
    )
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
    for (id, name, floor) in [
        (tier, "Subscription", None),
        (Uuid::new_v4(), "Spending", Some(700_i64)),
    ] {
        sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,discount_basis_points,monthly_credits,configured_by,spend_floor_cents)
            VALUES($1,$2,true,0,1000,5,$3,$4)")
            .bind(id).bind(name).bind(user).bind(floor).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,checkout_expires_at)
        VALUES($1,$2,$3,'price_Fixture',1000,'http://localhost',now()+interval '1 hour')")
        .bind(subscription).bind(user).bind(tier).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO membership_subscription_invoices(invoice_id,subscription_id,starts_at,ends_at,paid_cents)
        VALUES('in_Fixture',$1,now()-interval '1 day',now()+interval '29 days',1000)")
        .bind(subscription).execute(&db).await.unwrap();
    let charged = Uuid::new_v4();
    let unrelated = Uuid::new_v4();
    for id in [charged, unrelated] {
        sqlx::query(
            "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
            VALUES($1,$2,$2,5,'Fixture',now()+interval '3 days')",
        )
        .bind(id)
        .bind(user)
        .execute(&db)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO membership_monthly_grants(user_id,month,tier_id,grant_id,stripe_invoice)
        VALUES($1,date_trunc('month',now())::date,$2,$3,'in_Fixture')",
    )
    .bind(user)
    .bind(tier)
    .bind(charged)
    .execute(&db)
    .await
    .unwrap();

    let refund = |id: &str, amount, status: &str| StripeRefund {
        id: id.to_owned(),
        payment_intent: "pi_Fixture".into(),
        currency: "cad".into(),
        status: status.to_owned(),
        amount,
        created: 1_800_000_000,
        metadata: Value::Null,
    };
    let remote = Router::new()
        .route("/v1/invoice_payments", get(|| async {
            Json(json!({"has_more":false,"data":[{"invoice":"in_Fixture","livemode":false,"status":"paid",
                "currency":"cad","amount_paid":1000,"is_default":true,
                "payment":{"type":"payment_intent","payment_intent":"pi_Fixture"}}]}))
        }))
        .route("/v1/payment_intents/pi_Fixture", get(|| async {
            Json(json!({"id":"pi_Fixture","customer":"cus_Fixture","amount_received":1000,"livemode":false,
                "status":"succeeded","currency":"cad"}))
        }))
        .route("/v1/refunds", get(|| async {
            Json(json!({"has_more":false,"data":[{"id":"re_Partial","amount":200,"currency":"cad",
                "payment_intent":"pi_Fixture","created":1_800_000_000,"status":"succeeded"}]}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap()).leak();
    let handler = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let gateway = stripe::Stripe::fixture(base);
    let invoice = Invoice {
        paid_cents: 1000,
        stripe_customer: Some("cus_Fixture".into()),
    };
    let recorded = remote_payments(&gateway, "in_Fixture", &invoice)
        .await
        .unwrap();
    assert_eq!(recorded[0].intent, "pi_Fixture");
    assert!(
        remote_payments(&gateway, "in_Other", &invoice)
            .await
            .is_err()
    );
    handler.abort();

    let sync = |refunds| {
        apply(
            &db,
            "in_Fixture",
            vec![Payment {
                intent: "pi_Fixture".into(),
                paid_cents: 1000,
                refunds,
            }],
            Some(user),
        )
    };
    let (a, b) = tokio::join!(
        apply(&db, "in_Fixture", recorded, Some(user)),
        sync(vec![
            refund("re_Partial", 200, "succeeded"),
            refund("re_Pending", 800, "pending")
        ])
    );
    a.unwrap();
    b.unwrap();
    let totals = || async {
        sqlx::query_as::<_, (i32, i32)>("SELECT paid_cents,refunded_cents FROM membership_subscription_invoices WHERE invoice_id='in_Fixture'")
            .fetch_one(&db).await.unwrap()
    };
    let membership = || async {
        sqlx::query_scalar::<_, String>("SELECT source FROM effective_membership($1)")
            .bind(user)
            .fetch_optional(&db)
            .await
            .unwrap()
    };
    assert_eq!(totals().await, (1000, 200));
    assert_eq!(membership().await.as_deref(), Some("subscription"));
    let dispute = |event: &'static str, status: &'static str, at: i64| {
        super::super::disputes::ingest(
            &db,
            event,
            "charge.dispute.updated",
            Some(at),
            json!({"id":"du_MembershipFixture","payment_intent":"pi_Fixture",
                "currency":"cad","amount":1000,"reason":"fraudulent","status":status,"livemode":false}),
        )
    };
    dispute("evt_MembershipOpened","needs_response",1_800_000_001).await.unwrap();
    dispute("evt_MembershipOpened","needs_response",1_800_000_001).await.unwrap();
    assert!(membership().await.is_none());
    assert!(sqlx::query_scalar::<_, bool>("SELECT membership_credit_dispute_held($1)")
        .bind(charged).fetch_one(&db).await.unwrap());
    assert_eq!(sqlx::query_scalar::<_, i64>(
        "SELECT qualifying_cents::bigint FROM membership_dispute_adjusted_invoices WHERE invoice_id='in_Fixture'"
    ).fetch_one(&db).await.unwrap(),0);
    dispute("evt_MembershipWon","won",1_800_000_003).await.unwrap();
    dispute("evt_MembershipStale","under_review",1_800_000_002).await.unwrap();
    assert_eq!(membership().await.as_deref(), Some("subscription"));
    assert!(!sqlx::query_scalar::<_, bool>("SELECT membership_credit_dispute_held($1)")
        .bind(charged).fetch_one(&db).await.unwrap());

    sqlx::query("UPDATE membership_tiers SET enabled=false WHERE id=$1")
        .bind(tier)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(membership().await.as_deref(), Some("spending"));
    sqlx::query("UPDATE membership_tiers SET enabled=true WHERE id=$1")
        .bind(tier)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        sync(vec![refund("re_Excess", 801, "succeeded")])
            .await
            .is_err()
    );
    assert_eq!(totals().await, (1000, 200));
    sync(vec![refund("re_Pending", 800, "succeeded")])
        .await
        .unwrap();
    sync(vec![refund("re_Partial", 200, "succeeded")])
        .await
        .unwrap();
    assert_eq!(totals().await, (1000, 1000));
    assert!(membership().await.is_none());
    let revoked: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM studio_credit_grants WHERE revoked_at IS NOT NULL")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(revoked, vec![charged]);
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn split_payments_guard_concurrent_requests_and_apply_signed_refunds(db: PgPool) {
    let user = Uuid::new_v4();
    let subscription = Uuid::new_v4();
    let tier = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users(id,email,password_hash,display_name)
                 VALUES($1,'split-refund@example.test','unused','Fixture')",
    )
    .bind(user)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,discount_basis_points,monthly_credits,configured_by)
                 VALUES($1,'Split',true,0,1000,0,$2)")
        .bind(tier).bind(user).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO membership_subscriptions(id,user_id,tier_id,price_id,unit_cents,return_url,
                checkout_expires_at,stripe_customer,stripe_subscription)
                VALUES($1,$2,$3,'price_Split',1000,'http://localhost',now()+interval '1 hour','cus_Split','sub_Split')")
        .bind(subscription).bind(user).bind(tier).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO membership_subscription_invoices(invoice_id,subscription_id,starts_at,ends_at,paid_cents)
                VALUES('in_Split',$1,now()-interval '1 day',now()+interval '29 days',1000)")
        .bind(subscription).execute(&db).await.unwrap();

    let id = Uuid::new_v4();
    let remote = Router::new()
        .route("/v1/invoice_payments", get(|| async {
            Json(json!({"has_more":false,"data":[
                {"invoice":"in_Split","livemode":false,"status":"paid","currency":"cad","amount_paid":350,
                 "payment":{"type":"payment_intent","payment_intent":"pi_Alpha"}},
                {"invoice":"in_Split","livemode":false,"status":"paid","currency":"cad","amount_paid":650,
                 "payment":{"type":"payment_intent","payment_intent":"pi_Beta"}}
            ]}))
        }))
        .route("/v1/payment_intents/{intent}", get(|Path(intent): Path<String>| async move {
            let amount = if intent == "pi_Alpha" { 350 } else { 650 };
            Json(json!({"id":intent,"customer":"cus_Split","amount_received":amount,
                        "livemode":false,"status":"succeeded","currency":"cad"}))
        }))
        .route("/v1/refunds", get(|| async { Json(json!({"has_more":false,"data":[]})) })
            .post(move |headers: HeaderMap, axum::extract::Form(form): axum::extract::Form<std::collections::HashMap<String,String>>| async move {
                assert_eq!(headers["Idempotency-Key"], format!("ravan-membership-refund-{id}"));
                assert_eq!(form["payment_intent"], "pi_Beta");
                assert_eq!(form["amount"], "650");
                assert_eq!(form["metadata[ravan_membership_refund]"], id.to_string());
                Json(json!({"id":"re_App","payment_intent":"pi_Beta","amount":650,"currency":"cad",
                    "created":1_800_000_000,"status":"succeeded","metadata":{"ravan_membership_refund":id}}))
            }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap()).leak();
    let handler = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let gateway = stripe::Stripe::fixture(base);

    sync_paid(&db, &gateway, subscription, "in_Split")
        .await
        .unwrap();
    assert!(
        customer_invoice(&db, Uuid::new_v4(), "in_Split")
            .await
            .is_err()
    );
    let event = |amount, id| {
        json!({"id":id,"payment_intent":"pi_Alpha","amount":amount,
        "currency":"cad","created":1_800_000_000,"status":"succeeded"})
    };
    assert!(
        on_refund_event(&db, &event(351, "re_TooMuch"))
            .await
            .is_err()
    );
    let external = event(350, "re_External");
    let (a, b) = tokio::join!(
        on_refund_event(&db, &external),
        on_refund_event(&db, &external)
    );
    a.unwrap();
    b.unwrap();
    let expected = |key| RefundInput {
        key,
        payment_intent: "pi_Beta".into(),
        amount_cents: 650,
        reason: "Fixture".into(),
        password: String::new(),
    };
    let input = expected(id);
    let competing = expected(Uuid::new_v4());
    let (a, b) = tokio::join!(
        reserve_refund(&db, "in_Split", user, &input, 1),
        reserve_refund(&db, "in_Split", user, &competing, 1),
    );
    assert!(a.is_err() && b.is_err());
    let (a, b) = tokio::join!(
        reserve_refund(&db, "in_Split", user, &input, 0),
        reserve_refund(&db, "in_Split", user, &input, 0),
    );
    let request = a.unwrap();
    assert_eq!(request.requested_at, b.unwrap().requested_at);
    assert!(
        reserve_refund(&db, "in_Split", user, &competing, 0)
            .await
            .is_err()
    );
    send_refund(&db, &gateway, "in_Split", &input, request)
        .await
        .unwrap();
    let retry = reserve_refund(&db, "in_Split", user, &input, 0)
        .await
        .unwrap();
    assert_eq!(retry.status, "succeeded");
    send_refund(&db, &gateway, "in_Split", &input, retry)
        .await
        .unwrap();
    let totals: (i32, i64, i64) = sqlx::query_as(
        "SELECT refunded_cents,
            (SELECT count(*) FROM membership_subscription_refunds WHERE invoice_id='in_Split'),
            (SELECT count(*) FROM membership_subscription_refund_requests WHERE invoice_id='in_Split')
         FROM membership_subscription_invoices WHERE invoice_id='in_Split'",
    )
    .fetch_one(&db).await.unwrap();
    assert_eq!(totals, (1000, 2, 1));
    handler.abort();
}

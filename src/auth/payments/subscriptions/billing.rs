use super::*;

const UNSUPPORTED_PAYMENT: Error = Error(
    StatusCode::CONFLICT,
    "Refund reconciliation requires a single default Stripe card payment for this invoice",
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
}

async fn remote_refunds(
    gateway: &stripe::Stripe,
    invoice_id: &str,
    invoice: &Invoice,
) -> Result<(String, Vec<StripeRefund>)> {
    if !provider_id(invoice_id, "in_") {
        return Err(bad());
    }
    let route = format!("/invoice_payments?invoice={invoice_id}&status=paid&limit=2");
    let payments: List<Value> = stripe::decode(gateway.request(Method::GET, &route)?).await?;
    let payment = match payments.data.as_slice() {
        [payment] if !payments.has_more => payment,
        _ => return Err(UNSUPPORTED_PAYMENT),
    };
    if payment["invoice"] != invoice_id
        || payment["livemode"] != false
        || payment["status"] != "paid"
        || payment["currency"] != "cad"
        || payment["amount_paid"] != invoice.paid_cents
        || payment["is_default"] != true
        || payment["payment"]["type"] != "payment_intent"
    {
        return Err(UNSUPPORTED_PAYMENT);
    }
    let intent = string(payment, "/payment/payment_intent")?;
    if !stripe::intent_id(intent) {
        return Err(GATEWAY);
    }
    let captured: Value =
        stripe::decode(gateway.request(Method::GET, &format!("/payment_intents/{intent}"))?)
            .await?;
    if captured["livemode"] != false
        || captured["id"] != intent
        || captured["currency"] != "cad"
        || captured["status"] != "succeeded"
        || captured["amount_received"] != invoice.paid_cents
        || captured["customer"].as_str() != invoice.stripe_customer.as_deref()
        || invoice.stripe_customer.is_none()
    {
        return Err(UNSUPPORTED_PAYMENT);
    }
    let refunds: List<StripeRefund> = stripe::decode(gateway.request(
        Method::GET,
        &format!("/refunds?payment_intent={intent}&limit=100"),
    )?)
    .await?;
    if refunds.has_more {
        return Err(GATEWAY);
    }
    Ok((intent.to_owned(), refunds.data))
}

async fn apply(
    db: &PgPool,
    invoice: &str,
    intent: &str,
    refunds: Vec<StripeRefund>,
    actor: Option<Uuid>,
) -> Result<()> {
    let mut tx = db.begin().await?;
    studio::cost::policy_lock(&mut tx).await?;
    let (paid, previous, current_intent): (i32, i32, Option<String>) = sqlx::query_as(
        "SELECT paid_cents,refunded_cents,stripe_payment_intent FROM membership_subscription_invoices
        WHERE invoice_id=$1 FOR UPDATE",
    )
    .bind(invoice)
    .fetch_one(&mut *tx)
    .await?;
    if current_intent
        .as_deref()
        .is_some_and(|bound| bound != intent)
    {
        return Err(GATEWAY);
    }

    for refund in refunds.into_iter().filter(|r| r.status == "succeeded") {
        let created = DateTime::from_timestamp(refund.created, 0).ok_or(GATEWAY)?;
        if refund.amount <= 0
            || refund.currency != "cad"
            || refund.payment_intent != intent
            || !super::super::refunds::refund_id(&refund.id)
        {
            return Err(GATEWAY);
        }
        let result = sqlx::query(
            "INSERT INTO membership_subscription_refunds(stripe_refund,invoice_id,amount_cents,created_at)
            VALUES($1,$2,$3,$4) ON CONFLICT(stripe_refund) DO UPDATE SET stripe_refund=excluded.stripe_refund
            WHERE membership_subscription_refunds.invoice_id=excluded.invoice_id
              AND membership_subscription_refunds.amount_cents=excluded.amount_cents
              AND membership_subscription_refunds.created_at=excluded.created_at",
        )
        .bind(refund.id)
        .bind(invoice)
        .bind(refund.amount)
        .bind(created)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 {
            return Err(GATEWAY);
        }
    }

    let refunded: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(amount_cents),0) FROM membership_subscription_refunds WHERE invoice_id=$1",
    )
    .bind(invoice)
    .fetch_one(&mut *tx)
    .await?;
    let refunded = i32::try_from(refunded).map_err(|_| GATEWAY)?;
    if refunded > paid {
        return Err(GATEWAY);
    }
    sqlx::query("UPDATE membership_subscription_invoices SET refunded_cents=$2,stripe_payment_intent=$3 WHERE invoice_id=$1")
        .bind(invoice).bind(refunded).bind(intent).execute(&mut *tx).await?;
    if paid > 0 && refunded == paid {
        sqlx::query("UPDATE studio_credit_grants g SET revoked_at=now()
            FROM membership_monthly_grants mg WHERE mg.stripe_invoice=$1 AND mg.grant_id=g.id AND g.revoked_at IS NULL")
            .bind(invoice).execute(&mut *tx).await?;
    }
    if refunded != previous {
        sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details)
            VALUES($1,'membership.refunds.reconciled',jsonb_build_object('invoice',$2::text,'refunded_cents',$3::int))")
            .bind(actor).bind(invoice).bind(refunded).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(in crate::auth::payments) async fn on_refund_event(db: &PgPool, object: &Value) -> Result<()> {
    let Some(intent) = object["payment_intent"].as_str() else {
        return Ok(());
    };
    if object["status"] != "succeeded" || !stripe::intent_id(intent) {
        return Ok(());
    }
    let invoice: Option<String> = sqlx::query_scalar(
        "SELECT invoice_id FROM membership_subscription_invoices WHERE stripe_payment_intent=$1",
    )
    .bind(intent)
    .fetch_optional(db)
    .await?;
    if let Some(invoice) = invoice {
        let refund = serde_json::from_value(object.clone()).map_err(|_| GATEWAY)?;
        apply(db, &invoice, intent, vec![refund], None).await?;
    }
    Ok(())
}

async fn history(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(user): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "payments.reconcile").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(i) ORDER BY starts_at DESC, invoice_id),'[]')::text FROM (
            SELECT i.invoice_id,i.starts_at,i.ends_at,i.billing_interval,i.paid_cents,i.refunded_cents,
              (SELECT coalesce(jsonb_agg(jsonb_build_object('id',r.stripe_refund,'amount_cents',r.amount_cents,
                  'at',r.created_at) ORDER BY r.created_at,r.stripe_refund),'[]')
               FROM membership_subscription_refunds r WHERE r.invoice_id=i.invoice_id) AS refunds
            FROM membership_subscription_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
            WHERE s.user_id=$1 ORDER BY starts_at DESC,invoice_id LIMIT 100
        ) i",
    )
    .bind(user)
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
    let invoice: Invoice = sqlx::query_as(
        "SELECT i.paid_cents,s.stripe_customer FROM membership_subscription_invoices i
        JOIN membership_subscriptions s ON s.id=i.subscription_id WHERE i.invoice_id=$1 AND s.user_id=$2",
    )
    .bind(&invoice_id)
    .bind(user)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    if invoice.paid_cents == 0 {
        return Err(UNSUPPORTED_PAYMENT);
    }
    let gateway = stripe::Stripe::configured().ok_or(OFFLINE)?;
    let (intent, refunds) = remote_refunds(&gateway, &invoice_id, &invoice).await?;
    apply(&db, &invoice_id, &intent, refunds, Some(actor)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/membership/subscriptions/{user}/invoices",
            get(history),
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
    let (intent, recorded) = remote_refunds(&gateway, "in_Fixture", &invoice)
        .await
        .unwrap();
    assert_eq!(intent, "pi_Fixture");
    assert!(
        remote_refunds(&gateway, "in_Other", &invoice)
            .await
            .is_err()
    );
    handler.abort();

    let sync = |refunds| apply(&db, "in_Fixture", "pi_Fixture", refunds, Some(user));
    let (a, b) = tokio::join!(
        sync(recorded),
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

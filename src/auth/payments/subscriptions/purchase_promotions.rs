use super::*;

#[derive(Default, Deserialize)]
pub(super) struct Choice {
    pub(super) promo_code: Option<String>,
    pub(super) promotion_version: Option<String>,
}

#[derive(FromRow)]
pub(super) struct Plan {
    pub(super) price_id: String,
    pub(super) unit_cents: i32,
    pub(super) price_floor_cents: i32,
    pub(super) billing_interval: String,
}

const REVIEW: Error = Error(
    StatusCode::CONFLICT,
    "Review the current membership price before continuing",
);

pub(super) async fn plan(tx: &mut Transaction<'_, Postgres>, tier: Uuid) -> Result<Plan> {
    sqlx::query_as(
        "SELECT stripe_price_id AS price_id,subscription_cents AS unit_cents,billing_interval,price_floor_cents
         FROM membership_tiers WHERE id=$1 AND enabled AND stripe_price_id IS NOT NULL FOR SHARE",
    )
    .bind(tier)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(UNAVAILABLE)
}

pub(super) async fn review(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    cents: i32,
    floor: i32,
    choice: &Choice,
    reserve: bool,
) -> Result<Option<promotions::Applied>> {
    let promo = promotions::review_service_price(
        tx,
        user,
        promotions::Service::Membership,
        choice.promo_code.as_deref(),
        promotions::ServicePrice {
            subtotal: i64::from(cents),
            floor: i64::from(floor),
            membership_discount: false,
        },
        reserve,
    )
    .await?;
    if reserve && promotions::version(promo.as_ref())? != choice.promotion_version {
        return Err(REVIEW);
    }
    Ok(promo)
}

pub(super) fn ensure_review(record: &Enrollment, choice: &Choice) -> Result<()> {
    if choice.promotion_version != record.purchase_promotion_version {
        return Err(REVIEW);
    }
    Ok(())
}

pub(super) async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(tier): Path<Uuid>,
    axum::extract::Query(choice): axum::extract::Query<Choice>,
) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    if !available(&db).await? {
        return Err(OFFLINE);
    }
    let mut tx = db.begin().await?;
    let pending: Option<Enrollment> = sqlx::query_as(
        "SELECT * FROM membership_subscriptions WHERE user_id=$1 AND ended_at IS NULL
         AND (checkout_attempted OR checkout_expires_at>now())",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(record) = pending {
        if record.stripe_subscription.is_some() || record.tier_id != tier {
            return Err(UNAVAILABLE);
        }
        let credits: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum((snapshot->>'credits')::int),0)
             FROM commerce_promotion_redemptions WHERE membership_subscription_id=$1",
        )
        .bind(record.id)
        .fetch_one(&mut *tx)
        .await?;
        return Ok(private(json!({
            "first_subtotal_cents":record.unit_cents-record.purchase_discount_cents,
            "recurring_cents":record.unit_cents,"billing_interval":record.billing_interval,
            "promotion_codes":record.purchase_promotion_codes,"discount_cents":record.purchase_discount_cents,
            "bonus_credits":credits,"promotion_version":record.purchase_promotion_version,
        })));
    }
    let plan = plan(&mut tx, tier).await?;
    let promo = review(
        &mut tx,
        user,
        plan.unit_cents,
        plan.price_floor_cents,
        &choice,
        false,
    )
    .await?;
    let discount = promo.as_ref().map_or(0, |promo| promo.discount_cents);
    Ok(private(json!({
        "first_subtotal_cents":i64::from(plan.unit_cents)-discount,
        "recurring_cents":plan.unit_cents,"billing_interval":plan.billing_interval,
        "promotion_codes":promo.as_ref().map(|promo| &promo.code),"discount_cents":discount,
        "bonus_credits":promo.as_ref().map_or(0, |promo| promo.credits),
        "promotion_version":promotions::version(promo.as_ref())?,
    })))
}

pub(super) async fn coupon(
    gateway: &stripe::Stripe,
    record: &Enrollment,
) -> Result<Option<String>> {
    if record.purchase_discount_cents == 0 {
        return Ok(None);
    }
    let id = format!("ravan_member_{}", record.id.simple());
    let amount = record.purchase_discount_cents.to_string();
    let expires = record.checkout_expires_at.timestamp().to_string();
    let order = record.id.to_string();
    let value: Value = stripe::decode(form(
        gateway.request(Method::POST, "/coupons")?.header(
            "Idempotency-Key",
            format!("ravan-membership-coupon-{order}"),
        ),
        &[
            ("id", &id),
            ("amount_off", &amount),
            ("currency", "cad"),
            ("duration", "once"),
            ("max_redemptions", "1"),
            ("redeem_by", &expires),
            ("name", "Ravan3D membership promotion"),
            ("metadata[ravan_membership]", &order),
        ],
    )?)
    .await?;
    if value["id"] != id
        || value["object"] != "coupon"
        || value["livemode"] != stripe::livemode()
        || value["amount_off"] != record.purchase_discount_cents
        || value["currency"] != "cad"
        || value["duration"] != "once"
        || value["max_redemptions"] != 1
        || value["redeem_by"].as_i64() != Some(record.checkout_expires_at.timestamp())
        || membership_id(&value, "/metadata/ravan_membership")? != Some(record.id)
    {
        return Err(GATEWAY);
    }
    Ok(Some(id))
}

pub(super) fn initial_amount(
    record: &Enrollment,
    invoice: &Value,
    paid: i32,
) -> Result<Option<i32>> {
    if record.purchase_promotion_version.is_none()
        || invoice["billing_reason"] != "subscription_create"
    {
        return Ok(None);
    }
    if record.purchase_promotion_invoice.is_some() {
        return Err(GATEWAY);
    }
    let discount = invoice["total_discount_amounts"]
        .as_array()
        .ok_or(GATEWAY)?
        .iter()
        .try_fold(0_i64, |sum, line| {
            let amount = line["amount"]
                .as_i64()
                .filter(|amount| *amount >= 0)
                .ok_or(GATEWAY)?;
            sum.checked_add(amount).ok_or(GATEWAY)
        })?;
    let discounted = record
        .unit_cents
        .checked_sub(record.purchase_discount_cents)
        .filter(|amount| *amount >= 0)
        .ok_or(GATEWAY)?;
    if discount != i64::from(record.purchase_discount_cents)
        || invoice["subtotal_excluding_tax"] != record.unit_cents
        || invoice["total_excluding_tax"] != discounted
        || invoice["total"] != paid
        || paid < discounted
    {
        return Err(GATEWAY);
    }
    Ok(Some(discounted))
}

pub(super) async fn attach_invoice(
    tx: &mut Transaction<'_, Postgres>,
    enrollment: Uuid,
    invoice: &str,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE membership_subscriptions SET purchase_promotion_invoice=$2
         WHERE id=$1 AND purchase_promotion_invoice IS NULL
           AND EXISTS (SELECT 1 FROM membership_subscription_invoices WHERE invoice_id=$2 AND subscription_id=$1)",
    ).bind(enrollment).bind(invoice).execute(&mut **tx).await?;
    if result.rows_affected() != 1 {
        return Err(GATEWAY);
    }
    promotions::membership_paid(tx, enrollment).await?;
    Ok(())
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn first_membership_invoice_applies_one_coupon_and_releases_refunded_promotions(db: PgPool) {
    let user = Uuid::new_v4();
    let second = Uuid::new_v4();
    let tier = Uuid::new_v4();
    for (id, email) in [
        (user, "promo-member@example.test"),
        (second, "next-member@example.test"),
    ] {
        sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,'fixture','Fixture')")
            .bind(id).bind(email).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO membership_tiers(id,name,enabled,priority,discount_basis_points,monthly_credits,
        configured_by,stripe_price_id,subscription_cents)
        VALUES($1,'Fixture promotion plan',true,1,500,2,$2,'price_MemberPromo',1000)")
        .bind(tier).bind(user).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO promotion_codes(id,code,enabled,kind,amount,membership_stack,max_uses,max_per_customer,
        actor,scopes,stackable,refund_restores_use)
        VALUES(gen_random_uuid(),'MEMBERFIX',true,'fixed',301,false,1,1,$1,ARRAY['membership'],true,true),
              (gen_random_uuid(),'MEMBERBONUS',true,'credits',3,false,1,1,$1,ARRAY['membership'],true,true)")
        .bind(user).execute(&db).await.unwrap();

    let mut choice = Choice {
        promo_code: Some("MEMBERFIX,MEMBERBONUS".into()),
        promotion_version: None,
    };
    let mut tx = db.begin().await.unwrap();
    let preview = review(&mut tx, user, 1000, 0, &choice, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((preview.discount_cents, preview.credits), (301, 3));
    choice.promotion_version = promotions::version(Some(&preview)).unwrap();
    tx.commit().await.unwrap();
    let record = enrollment(&db, user, tier, "http://localhost", &choice)
        .await
        .unwrap();
    assert_eq!(
        enrollment(&db, user, tier, "http://localhost", &choice)
            .await
            .unwrap()
            .id,
        record.id
    );
    assert!(
        enrollment(&db, second, tier, "http://localhost", &choice)
            .await
            .is_err()
    );

    let id = record.id;
    let expires = record.checkout_expires_at.timestamp();
    let remote = Router::new()
        .route("/v1/prices/price_MemberPromo", get(|| async {
            Json(json!({"id":"price_MemberPromo","active":true,"livemode":false,"currency":"cad","unit_amount":1000,
                "billing_scheme":"per_unit","tax_behavior":"exclusive","recurring":{"interval":"month","interval_count":1,"usage_type":"licensed"}}))
        }))
        .route("/v1/coupons", post(move |h: HeaderMap, axum::extract::Form(fields): axum::extract::Form<std::collections::HashMap<String,String>>| async move {
            assert_eq!(h["Idempotency-Key"], format!("ravan-membership-coupon-{id}"));
            assert_eq!(fields["amount_off"], "301");
            assert_eq!(fields["duration"], "once");
            assert_eq!(fields["max_redemptions"], "1");
            Json(json!({"id":fields["id"],"object":"coupon","livemode":false,"amount_off":301,"currency":"cad",
                "duration":"once","max_redemptions":1,"redeem_by":expires,"metadata":{"ravan_membership":id}}))
        }))
        .route("/v1/checkout/sessions", post(move |axum::extract::Form(fields): axum::extract::Form<std::collections::HashMap<String,String>>| async move {
            assert_eq!(fields["discounts[0][coupon]"],format!("ravan_member_{}",id.simple()));
            assert_eq!(fields["payment_method_collection"], "always");
            Json(json!({"id":"cs_test_MemberPromo","mode":"subscription","livemode":false,
                "client_reference_id":id,"metadata":{"ravan_membership":id},"expires_at":expires,"status":"open",
                "currency":"cad","amount_subtotal":1000,"total_details":{"amount_discount":301}}))
        }))
        .route("/v1/invoice_payments", get(|| async {
            Json(json!({"has_more":false,"data":[{"invoice":"in_MemberPromo","livemode":false,"status":"paid",
                "currency":"cad","amount_paid":790,"payment":{"type":"payment_intent","payment_intent":"pi_MemberPromo"}}]}))
        }))
        .route("/v1/payment_intents/pi_MemberPromo", get(|| async {
            Json(json!({"id":"pi_MemberPromo","customer":"cus_MemberPromo","amount_received":790,"livemode":false,
                "status":"succeeded","currency":"cad"}))
        }))
        .route("/v1/refunds", get(|| async { Json(json!({"has_more":false,"data":[]})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap()).leak();
    let handle = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let gateway = stripe::Stripe::fixture(base);
    let session = remote_checkout(&db, &gateway, &record).await.unwrap();
    let mut wrong_session = session.clone();
    wrong_session["total_details"]["amount_discount"] = json!(300);
    assert!(record_checkout(&db, id, &wrong_session).await.is_err());
    record_checkout(&db, id, &session).await.unwrap();

    let now = Utc::now().timestamp();
    let invoice = json!({"id":"in_MemberPromo","customer":"cus_MemberPromo","status":"paid","livemode":false,
        "currency":"cad","billing_reason":"subscription_create","amount_paid":790,"total":790,
        "subtotal_excluding_tax":1000,"total_excluding_tax":699,"total_discount_amounts":[{"amount":301}],
        "parent":{"subscription_details":{"subscription":"sub_MemberPromo","metadata":{"ravan_membership":id}}},
        "lines":{"has_more":false,"data":[{"currency":"cad","quantity":1,"amount":1000,
            "pricing":{"price_details":{"price":"price_MemberPromo"}},
            "parent":{"subscription_item_details":{"subscription":"sub_MemberPromo","proration":false}},
            "period":{"start":now-60,"end":now+30*86400}}]}});
    let mut wrong_invoice = invoice.clone();
    wrong_invoice["total_discount_amounts"][0]["amount"] = json!(302);
    assert!(invoice_paid(&db, id, &wrong_invoice).await.is_err());
    let (a, b) = tokio::join!(
        invoice_paid(&db, id, &invoice),
        invoice_paid(&db, id, &invoice)
    );
    a.unwrap();
    b.unwrap();
    let grants = || async {
        sqlx::query_scalar::<_,i64>("SELECT count(*) FROM commerce_promotion_redemptions r
          JOIN studio_credit_grants g ON g.id=r.grant_id WHERE r.membership_subscription_id=$1 AND g.revoked_at IS NULL")
            .bind(id).fetch_one(&db).await.unwrap()
    };
    assert_eq!(grants().await, 1);
    billing::sync_paid(&db, &gateway, id, "in_MemberPromo")
        .await
        .unwrap();
    let event = |id: &str, amount| {
        json!({"id":id,"payment_intent":"pi_MemberPromo","amount":amount,"currency":"cad",
                    "created":now,"status":"succeeded"})
    };
    billing::on_refund_event(&db, &event("re_MemberPromoPartial", 90))
        .await
        .unwrap();
    assert_eq!(grants().await, 1);
    assert!(
        enrollment(&db, second, tier, "http://localhost", &choice)
            .await
            .is_err()
    );
    billing::on_refund_event(&db, &event("re_MemberPromo", 700))
        .await
        .unwrap();
    assert_eq!(grants().await, 0);
    enrollment(&db, second, tier, "http://localhost", &choice)
        .await
        .unwrap();
    handle.abort();
}

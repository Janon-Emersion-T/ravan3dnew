use super::*;

fn event(p: &Payable, id: &str, status: &str, payment: &str) -> Value {
    json!({
        "id":id,"mode":"payment","status":status,"payment_status":payment,
        "amount_total":p.total_cents,"currency":"cad","client_reference_id":p.id,
        "metadata":{"payable":p.id,"customer":p.user_id,"price_version":p.price_version},
        "livemode":false,"expires_at":p.expires_at.timestamp(),
        "payment_intent":(payment=="paid").then_some("pi_FixturePaid"),
        "url":format!("https://checkout.stripe.com/c/pay/{id}#fixture")
    })
}

#[test]
fn webhook_signature_is_bounded_and_covers_the_raw_body() {
    use ring::hmac;
    let secret = "local-fixture-signing-key";
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let digest = hmac::sign(&key, b"1000.{\"event\":1}");
    let valid = digest
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut headers = HeaderMap::new();
    headers.insert(
        "stripe-signature",
        format!("t=1000,v1=stale,v1={valid}").parse().unwrap(),
    );
    assert!(stripe::verify(&headers, br#"{"event":1}"#, secret, 1000).is_ok());
    assert!(stripe::verify(&headers, br#"{"event":2}"#, secret, 1000).is_err());
    assert!(stripe::verify(&headers, br#"{"event":1}"#, secret, 1301).is_err());
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn checkout_reconciles_authenticated_payments_without_double_fulfillment(pool: PgPool) {
    let user = Uuid::new_v4();
    let other = Uuid::new_v4();
    let category = Uuid::new_v4();
    let product = Uuid::new_v4();
    for (id, email) in [
        (user, "buyer@example.test"),
        (other, "stranger@example.test"),
    ] {
        sqlx::query(
            "INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,'unused','Test')",
        )
        .bind(id)
        .bind(email)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Fixture')")
        .bind(category)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_products(id,category_id,name,description,slug,sku,price_cents,stock,made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g)
                VALUES($1,$2,'Fixture','','fixture','FIX',1000,0,false,true,'PLA','Blue',120,55,80,105)")
        .bind(product).bind(category).execute(&pool).await.unwrap();
    sqlx::query("UPDATE payment_settings SET stripe_enabled=true")
        .execute(&pool)
        .await
        .unwrap();

    let origin = "https://local.example.test";
    let order = seed_order(&pool, user, product).await;
    assert!(matches!(
        prepare(&pool, order, other, origin).await,
        Err(Error(StatusCode::NOT_FOUND, _))
    ));
    let unrestricted_order = seed_order(&pool, user, product).await;
    let restriction = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO commerce_payment_restrictions (id,method,order_id,customer_id,reason)
         VALUES ($1,'stripe',$2,$3,'Fixture order restriction')",
    )
    .bind(restriction)
    .bind(order)
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    assert!(matches!(
        prepare(&pool, order, user, origin).await,
        Err(Error(StatusCode::CONFLICT, _))
    ));
    let other_order_eligible: bool =
        sqlx::query_scalar("SELECT commerce_payment_allowed($1,'stripe')")
            .bind(unrestricted_order)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(other_order_eligible);
    sqlx::query("DELETE FROM commerce_payment_restrictions WHERE id=$1")
        .bind(restriction)
        .execute(&pool)
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        prepare(&pool, order, user, origin),
        prepare(&pool, order, user, origin)
    );
    let p = first.unwrap();
    assert_eq!(p.id, second.unwrap().id);
    assert!(
        orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None)
            .await
            .is_err()
    );

    let open = event(&p, "cs_test_Paid", "open", "unpaid");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Box::leak(format!("http://{}", listener.local_addr().unwrap()).into_boxed_str());
    let expected_key = format!("ravan-payable-{}", p.id);
    let expected_customer = p.user_id.to_string();
    let mock = Router::new().route(
        "/checkout/sessions",
        post(move |h: HeaderMap, body: String| {
            let response = open.clone();
            let expected_key = expected_key.clone();
            let expected_customer = expected_customer.clone();
            async move {
                assert_eq!(h["idempotency-key"], expected_key);
                let body = reqwest::Url::parse(&format!("http://localhost/?{body}")).unwrap();
                let fields = body
                    .query_pairs()
                    .collect::<std::collections::HashMap<_, _>>();
                assert_eq!(fields["line_items[0][price_data][unit_amount]"], "1050");
                assert_eq!(fields["metadata[customer]"], expected_customer);
                assert_eq!(fields["payment_method_types[0]"], "card");
                Json(response)
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let session = stripe::Stripe::fixture(base).create(&p).await.unwrap();
    assert!(stripe::checkout_url(&session).is_some());
    apply(&pool, &session, None, false).await.unwrap();
    assert_eq!(order_status(&pool, order).await, "awaiting_payment");

    let mut wrong = event(&p, "cs_test_Paid", "complete", "paid");
    wrong["amount_total"] = json!(1049);
    let wrong = serde_json::from_value(wrong).unwrap();
    assert!(
        apply(
            &pool,
            &wrong,
            Some(("evt_bad", "checkout.session.completed")),
            false
        )
        .await
        .is_err()
    );
    let paid = serde_json::from_value(event(&p, "cs_test_Paid", "complete", "paid")).unwrap();
    for _ in 0..2 {
        apply(
            &pool,
            &paid,
            Some(("evt_paid", "checkout.session.completed")),
            false,
        )
        .await
        .unwrap();
    }
    apply(&pool, &session, None, false).await.unwrap();
    assert_eq!(order_status(&pool, order).await, "paid");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payment_events")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );

    let refund_key = Uuid::new_v4();
    let input = || {
        serde_json::from_value(json!({"key":refund_key,"amount_cents":400,"reason":"Fixture partial refund","cash_returned":false})).unwrap()
    };
    let refund = refunds::prepare_refund(&pool, order, user, input())
        .await
        .unwrap();
    assert_eq!(
        refund.id,
        refunds::prepare_refund(&pool, order, user, input())
            .await
            .unwrap()
            .id
    );
    let excess=serde_json::from_value(json!({"key":Uuid::new_v4(),"amount_cents":651,"reason":"Over limit","cash_returned":false})).unwrap();
    assert!(
        refunds::prepare_refund(&pool, order, user, excess)
            .await
            .is_err()
    );
    let remote =
        serde_json::from_value(json!({"id":"re_Fixture","payment_intent":"pi_FixturePaid",
        "amount":400,"currency":"cad","status":"succeeded","metadata":{"ravan_refund":refund.id}}))
        .unwrap();
    for _ in 0..2 {
        refunds::apply_refund(&pool, &remote, Some(("evt_refund", "refund.updated")))
            .await
            .unwrap();
    }
    let history = refunds::history(&pool, order, false).await.unwrap();
    assert_eq!(history[0]["amount_cents"], 400);
    assert_eq!(history[0]["status"], "succeeded");
    assert!(history[0]["stripe_refund"].is_null());
    assert_eq!(order_status(&pool, order).await, "paid");
    let cash = seed_order(&pool, user, product).await;
    orders::transition(&pool, cash, orders::Action::ConfirmPayment, user, None)
        .await
        .unwrap();
    let manual=serde_json::from_value(json!({"key":Uuid::new_v4(),"amount_cents":1050,"reason":"Cash returned to customer","cash_returned":true})).unwrap();
    assert_eq!(
        refunds::prepare_refund(&pool, cash, user, manual)
            .await
            .unwrap()
            .status,
        "succeeded"
    );
    assert!(
        orders::transition(&pool, cash, orders::Action::Fulfill, user, None)
            .await
            .is_err()
    );

    let cancel = seed_order(&pool, user, product).await;
    let p = prepare(&pool, cancel, user, origin).await.unwrap();
    sqlx::query("UPDATE commerce_orders SET expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(cancel)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!orders::expire_one(&pool).await.unwrap());
    let expiry = serde_json::from_value(event(&p, "cs_test_Cancel", "expired", "unpaid")).unwrap();
    apply(&pool, &expiry, None, true).await.unwrap();
    apply(
        &pool,
        &expiry,
        Some(("evt_expired", "checkout.session.expired")),
        false,
    )
    .await
    .unwrap();
    assert_eq!(order_status(&pool, cancel).await, "cancelled");
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT stock FROM catalog_products WHERE id=$1")
            .bind(product)
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    let unstarted = seed_order(&pool, user, product).await;
    let overdue = seed_order(&pool, user, product).await;
    sqlx::query("UPDATE commerce_orders SET payment_method='stripe' WHERE id IN ($1,$2)")
        .bind(unstarted)
        .bind(overdue)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!orders::cancel_unstarted_stripe(&pool, unstarted, other).await.unwrap());
    assert!(orders::cancel_unstarted_stripe(&pool, unstarted, user).await.unwrap());
    assert!(orders::cancel_unstarted_stripe(&pool, unstarted, user).await.unwrap());
    assert_eq!(order_status(&pool, unstarted).await, "cancelled");
    sqlx::query("UPDATE commerce_orders SET expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(overdue)
        .execute(&pool)
        .await
        .unwrap();
    assert!(orders::expire_one(&pool).await.unwrap());
    assert_eq!(order_status(&pool, overdue).await, "expired");
    server.abort();
}

async fn seed_order(db: &PgPool, user: Uuid, product: Uuid) -> Uuid {
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
        subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at)
        VALUES($1,$2,$3,'cash_on_collection','collection','CAD',1000,50,1050,1,500,'Fixture','',now()+interval '2 hours')")
        .bind(order).bind(user).bind(Uuid::new_v4()).execute(db).await.unwrap();
    sqlx::query("INSERT INTO commerce_order_lines(id,order_id,product_id,origin,quantity,unit_cents,stock_reserved,specification)
        VALUES($1,$2,$3,'catalog_product',1,1000,true,'{}')")
        .bind(Uuid::new_v4()).bind(order).bind(product).execute(db).await.unwrap();
    order
}

async fn order_status(db: &PgPool, order: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM commerce_orders WHERE id=$1")
        .bind(order)
        .fetch_one(db)
        .await
        .unwrap()
}

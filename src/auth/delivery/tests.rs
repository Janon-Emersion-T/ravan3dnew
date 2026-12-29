use super::*;

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn destination_checkout_freezes_addresses_tax_and_stock(pool: PgPool) {
    let user = Uuid::new_v4();
    let stranger = Uuid::new_v4();
    let address = Uuid::new_v4();
    let category = Uuid::new_v4();
    let product = Uuid::new_v4();
    for (id, name) in [(user, "fixture-owner"), (stranger, "fixture-other")] {
        sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,'unused','Fixture')")
            .bind(id).bind(format!("{name}@example.test")).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO catalog_categories(id,name) VALUES($1,'Shipping fixtures')")
        .bind(category)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog_products(id,category_id,name,description,slug,sku,price_cents,stock,
        made_to_order,published,material,color,height_mm,width_mm,depth_mm,weight_g)
        VALUES($1,$2,'Fixture','','delivery-fixture','DEL',2000,2,false,true,'PLA','Blue',100,90,80,400)")
        .bind(product).bind(category).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO cart_lines(id,user_id,product_id,quantity) VALUES($1,$2,$3,2)")
        .bind(Uuid::new_v4())
        .bind(user)
        .bind(product)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO customer_addresses(id,user_id,label,recipient,line1,city,province,postal_code)
        VALUES($1,$2,'Home','Buyer','1 Fixture Street','Toronto','ON','M5V 1A1')",
    )
    .bind(address)
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE delivery_policy SET enabled=true,transfer_instructions='Isolated fixture only'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO delivery_zones(id,province,enabled,name,carrier,base_cents,per_kg_cents,tare_g,
        max_gross_g,length_mm,width_mm,height_mm,padding_mm,dim_divisor)
        VALUES($1,'ON',true,'Ontario','Fixture carrier',500,333,100,1000,200,150,150,10,5000)")
        .bind(Uuid::new_v4()).execute(&pool).await.unwrap();
    let selection = || Selection {
        shipping: address,
        billing: None,
        customization: None,
        manufacturing: None,
        promo_code: None,
        include_cart: false,
    };
    let mut tx = pool.begin().await.unwrap();
    let settings = policy(&mut tx).await.unwrap();
    let items = checkout::offers(&mut tx, user).await.unwrap();
    assert!(
        quote(&mut tx, user, selection(), &settings, &items, false)
            .await
            .is_err()
    );
    assert!(matches!(
        quote(&mut tx, stranger, selection(), &settings, &items, false).await,
        Err(Error(StatusCode::NOT_FOUND, _))
    ));
    tx.rollback().await.unwrap();
    sqlx::query("INSERT INTO delivery_tax_rules VALUES('ON',0,1300,0,0,false,true,false,false)")
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let settings = policy(&mut tx).await.unwrap();
    let items = checkout::offers(&mut tx, user).await.unwrap();
    let review = quote(&mut tx, user, selection(), &settings, &items, false)
        .await
        .unwrap();
    assert_eq!(review.packages[0].gross_g, 500);
    assert_eq!(review.packages[0].billable_g, 900);
    assert_eq!(
        (
            review.subtotal_cents,
            review.shipping_cents,
            review.tax_cents,
            review.total_cents
        ),
        (4000, 1600, 728, 6328)
    );
    let review_version = version(&items, &review).unwrap();
    tx.rollback().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO delivery_tax_registrations VALUES('ON','HST','Fixture',current_date-7,current_date-1,true)")
        .execute(&mut *tx).await.unwrap();
    let settings = policy(&mut tx).await.unwrap();
    assert!(quote(&mut tx, user, selection(), &settings, &items, false).await.is_err());
    sqlx::query("UPDATE delivery_tax_registrations SET expires_on=current_date+7")
        .execute(&mut *tx).await.unwrap();
    let exempt = Uuid::new_v4();
    sqlx::query("INSERT INTO delivery_tax_exemptions VALUES($1,$2,'ON','HST','Fixture',current_date-1,current_date+7,true)")
        .bind(exempt).bind(user).execute(&mut *tx).await.unwrap();
    let exempt_review = quote(&mut tx, user, selection(), &settings, &items, false).await.unwrap();
    assert_eq!(exempt_review.tax_cents,0);
    assert_eq!(exempt_review.tax_exemption_ids,vec![exempt]);
    assert_ne!(version(&items,&exempt_review).unwrap(), review_version);
    tx.rollback().await.unwrap();
    let key = Uuid::new_v4();
    let request = || Confirmation {
        key,
        quote_version: review_version.clone(),
        selection: selection(),
    };
    let (first, retry) = tokio::join!(place(&pool, user, request()), place(&pool, user, request()));
    let order = first.unwrap();
    assert_eq!(retry.unwrap(), order);
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT stock FROM catalog_products WHERE id=$1")
            .bind(product)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE customer_addresses SET line1='2 Example Street' WHERE id=$1")
        .bind(address)
        .execute(&pool)
        .await
        .unwrap();
    let Json(existing) = orders::order_detail(&pool, Some(user), order)
        .await
        .unwrap();
    assert_eq!(
        existing["delivery"]["shipping_address"]["line1"],
        "1 Fixture Street"
    );
    assert_eq!(existing["shipping_cents"], 1600);
    assert_eq!(existing["checkout_tax_evidence"]["shipping_tax_cents"], 208);
    assert_eq!(existing["items"][0]["checkout_tax_evidence"][0]["amount_cents"], 520);
    assert_eq!(existing["payment_method"], "bank_transfer");
    assert!(
        orders::order_detail(&pool, Some(stranger), order)
            .await
            .is_err()
    );
    orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None)
        .await
        .unwrap();
    assert!(
        orders::transition(&pool, order, orders::Action::Fulfill, user, None)
            .await
            .is_err()
    );
}

#[test]
fn canonical_canadian_addresses_match_destination() {
    assert_eq!(addresses::postal(" m5v1a1 ", "ON").unwrap(), "M5V 1A1");
    assert!(addresses::postal("M5V 1A1", "QC").is_err());
    assert!(addresses::postal("M5D 1A1", "ON").is_err());
    assert!(addresses::postal("M5V //", "ON").is_err());
}

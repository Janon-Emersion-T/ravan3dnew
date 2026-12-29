use super::*;
use axum::extract::Query;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Deserialize, Serialize, FromRow)]
struct Package {
    id: Uuid,
    name: String,
    credits: i32,
    price_cents: i64,
    expires_days: Option<i32>,
    enabled: bool,
}

#[derive(Deserialize)]
struct TaxRule {
    province: String,
    basis_points: i32,
}

#[derive(Deserialize)]
struct Selection {
    package: Uuid,
    billing: Uuid,
    promo_code: Option<String>,
}

#[derive(Deserialize)]
struct Confirm {
    key: Uuid,
    quote_version: String,
    #[serde(flatten)]
    choice: Selection,
}

#[derive(Serialize)]
struct Quote {
    package: Package,
    #[serde(skip_serializing_if = "Option::is_none")]
    promotion: Option<promotions::Applied>,
    billing: addresses::Address,
    tax_basis_points: i32,
    tax_cents: i64,
    total_cents: i64,
    instructions: String,
    hold_hours: i32,
}

async fn quote(tx: &mut Tx<'_>, user: Uuid, choice: Selection, reserve: bool) -> Result<Quote> {
    cost::permitted(tx, user).await?;
    let mut package: Package = sqlx::query_as(
        "SELECT id,name,credits,price_cents,expires_days,enabled FROM studio_credit_packages
        WHERE id=$1 AND enabled AND (customer_id IS NULL OR customer_id=$2) FOR SHARE",
    )
    .bind(choice.package)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)?;
    let billing = addresses::address(tx, user, choice.billing).await?;
    let tax_basis_points: i32 = sqlx::query_scalar(
        "SELECT basis_points FROM studio_service_tax_rules
        WHERE service='credits' AND province=$1::ca_province FOR SHARE",
    )
    .bind(&billing.province)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error(
        StatusCode::CONFLICT,
        "Credit sales tax has not been reviewed for this billing province",
    ))?;
    let (instructions, hold_hours): (String, i32) =
        sqlx::query_as("SELECT transfer_instructions,hold_hours FROM delivery_policy FOR SHARE")
            .fetch_one(&mut **tx)
            .await?;
    if instructions.trim().is_empty() {
        return Err(UNAVAILABLE);
    }
    let (floor, member): (i64, bool) = sqlx::query_as(
        "SELECT price_floor_cents,membership_discount FROM studio_credit_packages WHERE id=$1",
    )
    .bind(package.id)
    .fetch_one(&mut **tx)
    .await?;
    let price = service_pricing::member_price(tx, user, package.price_cents, floor, member).await?;
    package.price_cents = price.subtotal;
    let promotion = promotions::review_service_price(
        tx,
        user,
        promotions::Service::Credits,
        choice.promo_code.as_deref(),
        price,
        reserve,
    )
    .await?;
    let subtotal = package.price_cents - promotion.as_ref().map_or(0, |value| value.discount_cents);
    let tax_cents = (subtotal * i64::from(tax_basis_points) + 5000) / 10000;
    let total_cents = subtotal + tax_cents;
    Ok(Quote {
        package,
        promotion,
        billing,
        tax_basis_points,
        tax_cents,
        total_cents,
        instructions,
        hold_hours,
    })
}

fn version(quote: &Quote) -> Result<String> {
    Ok(digest(&encode(quote)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn listing(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    cost::permitted(&mut tx, user).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(p)-'configured_by'-'customer_id'-'price_floor_cents'-'membership_discount' || jsonb_build_object('price_cents',CASE WHEN p.membership_discount THEN greatest(p.price_floor_cents,membership_unit_cents(p.price_cents,coalesce((SELECT discount_basis_points FROM effective_membership($1)),0))) ELSE p.price_cents END) ORDER BY price_cents,id),'[]')::text
        FROM studio_credit_packages p WHERE enabled AND (customer_id IS NULL OR customer_id=$1)
          AND EXISTS(SELECT 1 FROM delivery_policy WHERE btrim(transfer_instructions)<>'')",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    Ok(private(parse(&raw)?))
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(choice): Query<Selection>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let quote = quote(&mut tx, user, choice, false).await?;
    Ok(private(
        json!({"quote":quote,"quote_version":version(&quote)?,"currency":"CAD"}),
    ))
}

async fn place(db: &PgPool, user: Uuid, input: Confirm) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let prior: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id,delivery_method FROM commerce_orders WHERE checkout_key=$1 AND user_id=$2",
    )
    .bind(input.key)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, method)) = prior {
        return if method == "studio_credits" {
            Ok(id)
        } else {
            Err(CHANGED)
        };
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commerce_orders WHERE user_id=$1 AND delivery_method='studio_credits'
        AND status='awaiting_payment'",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if count >= 2 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Finish or cancel an existing credit order first",
        ));
    }
    let quote = quote(&mut tx, user, input.choice, true).await?;
    if version(&quote)? != input.quote_version {
        return Err(CHANGED);
    }
    let p = &quote.package;
    let subtotal = quote.total_cents - quote.tax_cents;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,subtotal_cents,
        tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at)
        VALUES($1,$2,$3,'bank_transfer','studio_credits','CAD',$4,$5,$6,1,$7,'',$8,now()+make_interval(hours=>$9))")
        .bind(id).bind(user).bind(input.key).bind(subtotal).bind(quote.tax_cents).bind(quote.total_cents)
        .bind(quote.tax_basis_points).bind(&quote.instructions).bind(quote.hold_hours).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO studio_credit_purchases(order_id,package_id,configured_by,credits,expires_days,billing_snapshot)
        SELECT $1,id,configured_by,credits,expires_days,$3::jsonb FROM studio_credit_packages WHERE id=$2")
        .bind(id).bind(p.id).bind(encode(&quote.billing)?).execute(&mut *tx).await?;
    let line = json!({"name":p.name,"made_to_order":false,"credits":p.credits,"expires_days":p.expires_days});
    sqlx::query("INSERT INTO commerce_order_lines(id,order_id,origin,quantity,unit_cents,stock_reserved,specification)
        VALUES($1,$2,'studio_credits',1,$3,false,$4::jsonb)").bind(Uuid::new_v4()).bind(id)
        .bind(subtotal).bind(encode(&line)?).execute(&mut *tx).await?;
    promotions::record_redemption(&mut tx, user, id, quote.promotion.as_ref()).await?;
    crate::auth::payments::eligibility::require(&mut tx, id, None).await?;
    if quote.total_cents == 0 {
        orders::set_status(&mut tx, id, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(id)
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    Ok(private(json!({"id":place(&db,user,input).await?})))
}

pub(in crate::auth) async fn account_paid_order(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    let purchase: Option<(Uuid, Uuid, i32, Option<i32>)> = sqlx::query_as(
        "SELECT o.user_id,p.configured_by,p.credits,p.expires_days
        FROM studio_credit_purchases p JOIN commerce_orders o ON o.id=p.order_id
        WHERE p.order_id=$1 AND p.grant_id IS NULL",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((user, staff, credits, days)) = purchase else {
        return Ok(());
    };
    cost::policy_lock(tx).await?;
    let grant = Uuid::new_v4();
    sqlx::query("INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
        VALUES($1,$2,$3,$4,'Paid Studio credit package',CASE WHEN $5::integer IS NOT NULL THEN now()+make_interval(days=>$5) END)")
        .bind(grant).bind(user).bind(staff).bind(credits).bind(days).execute(&mut **tx).await?;
    sqlx::query("UPDATE studio_credit_purchases SET grant_id=$2 WHERE order_id=$1")
        .bind(order)
        .bind(grant)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(in crate::auth) async fn hold_for_refund(
    tx: &mut Tx<'_>,
    order: Uuid,
    amount: i64,
) -> Result<()> {
    let purchase: Option<(Uuid, i64)> = sqlx::query_as(
        "SELECT p.grant_id,o.total_cents FROM studio_credit_purchases p
        JOIN commerce_orders o ON o.id=p.order_id WHERE p.order_id=$1 AND p.grant_id IS NOT NULL",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((grant, total)) = purchase else {
        return Ok(());
    };
    cost::policy_lock(tx).await?;
    let available:bool=sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM studio_job_credit_allocations a JOIN studio_jobs j ON j.id=a.job_id
        WHERE a.grant_id=$1 AND j.credit_state<>'released')")
        .bind(grant).fetch_one(&mut **tx).await?;
    if !available || amount != total {
        return Err(Error(
            StatusCode::CONFLICT,
            "Credit packages can be refunded in full before any of their credits are used or reserved",
        ));
    }
    sqlx::query("UPDATE studio_credit_grants SET revoked_at=now() WHERE id=$1")
        .bind(grant)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(in crate::auth) async fn release_refund_hold(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    let grant: Option<Uuid> = sqlx::query_scalar(
        "SELECT grant_id FROM studio_credit_purchases WHERE order_id=$1 AND grant_id IS NOT NULL",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(grant) = grant {
        cost::policy_lock(tx).await?;
        sqlx::query("UPDATE studio_credit_grants SET revoked_at=NULL WHERE id=$1")
            .bind(grant)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn admin_listing(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "studio.sell_credits").await?;
    let raw:String=sqlx::query_scalar("SELECT jsonb_build_object(
        'packages',(SELECT coalesce(jsonb_agg(to_jsonb(p)-'configured_by' ORDER BY name,id),'[]') FROM studio_credit_packages p),
        'tax_rules',(SELECT coalesce(jsonb_agg(to_jsonb(t)-'service' ORDER BY province),'[]') FROM studio_service_tax_rules t WHERE service='credits')
        )::text").fetch_one(&db).await?;
    Ok(private(parse(&raw)?))
}

#[derive(Deserialize)]
struct PackageSettings {
    pricing: Option<service_pricing::Pricing>,
    #[serde(flatten)]
    package: Package,
    customer_id: Option<Uuid>,
}

async fn save_package(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<PackageSettings>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.sell_credits").await?;
    let mut p = input.package;
    let (price, floor, member) =
        service_pricing::configure(&db, &h, input.pricing.as_ref(), p.price_cents).await?;
    p.price_cents = price;
    let name = clean(&p.name, 80, false)?;
    if !(1..=1000).contains(&p.credits)
        || !(50..=10_000_000).contains(&p.price_cents)
        || p.expires_days
            .is_some_and(|days| !(1..=3650).contains(&days))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO studio_credit_packages(id,name,credits,price_cents,expires_days,enabled,configured_by,customer_id,price_floor_cents,membership_discount)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT(id) DO UPDATE SET name=excluded.name,credits=excluded.credits,
        price_cents=excluded.price_cents,expires_days=excluded.expires_days,enabled=excluded.enabled,configured_by=excluded.configured_by,customer_id=excluded.customer_id,price_floor_cents=excluded.price_floor_cents,membership_discount=excluded.membership_discount,updated_at=now()")
        .bind(p.id).bind(name).bind(p.credits).bind(p.price_cents).bind(p.expires_days).bind(p.enabled).bind(actor).bind(input.customer_id).bind(floor).bind(member)
        .execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.credit_package.configure",
        json!({"package":p,"customer_id":input.customer_id,"pricing":input.pricing,"floor_cents":floor}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_tax(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(rule): Json<TaxRule>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.sell_credits").await?;
    if !addresses::province(&rule.province) || !(0..=3000).contains(&rule.basis_points) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO studio_service_tax_rules(service,province,basis_points) VALUES('credits',$1::ca_province,$2)
        ON CONFLICT(service,province) DO UPDATE SET basis_points=excluded.basis_points",
    )
    .bind(&rule.province)
    .bind(rule.basis_points)
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        "studio.credit_package.tax",
        json!({"province":rule.province,"basis_points":rule.basis_points}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn credit_history(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(item)-'sort_key' ORDER BY created_at DESC, sort_key DESC),'[]')::text FROM (
            SELECT created_at,sort_key,action,units,operation,expires_at,free_allowance FROM (
                SELECT g.created_at,g.id::text AS sort_key,'grant' AS action,g.amount::bigint AS units,
                    NULL::text AS operation,g.expires_at,false AS free_allowance
                FROM studio_credit_grants g WHERE g.user_id=$1
                UNION ALL
                SELECT g.revoked_at,g.id::text,'revoked',g.amount::bigint,NULL,NULL,false
                FROM studio_credit_grants g WHERE g.user_id=$1 AND g.revoked_at IS NOT NULL
                UNION ALL
                SELECT e.created_at,lpad(e.id::text,20,'0'),e.action,
                    CASE WHEN j.uses_free_allowance THEN 1 ELSE coalesce(
                        (SELECT sum(a.credit_units) FROM studio_job_credit_allocations a WHERE a.job_id=j.id),0) END,
                    j.operation,NULL,j.uses_free_allowance
                FROM studio_jobs j JOIN studio_credit_events e ON e.job_id=j.id
                WHERE j.user_id=$1 AND (j.uses_free_allowance OR EXISTS(
                    SELECT 1 FROM studio_job_credit_allocations a WHERE a.job_id=j.id))
            ) activity
            ORDER BY created_at DESC,sort_key DESC LIMIT 50
         ) item",
    )
    .bind(user)
    .fetch_one(&db)
    .await?;
    Ok(private(parse(&raw)?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/credit-packages", get(listing))
        .route("/api/studio/credits/history", get(credit_history))
        .route(
            "/api/studio/credit-packages/quote",
            get(preview).post(confirm),
        )
        .route(
            "/api/admin/studio/credit-packages",
            get(admin_listing).post(save_package),
        )
        .route("/api/admin/studio/credit-packages/tax", post(save_tax))
}

#[cfg(test)]
#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn paid_credits_issue_once_and_refund_hold_prevents_spending(pool: PgPool) {
    let user = Uuid::new_v4();
    let package = Uuid::new_v4();
    let address = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users(id,email,password_hash,display_name,email_verified_at)
        VALUES($1,'credit-fixture@example.test','unused','Fixture',now())",
    )
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO customer_addresses(id,user_id,label,recipient,line1,city,province,postal_code)
        VALUES($1,$2,'Billing','Fixture','1 Example Street','Toronto','ON','M5V 1A1')",
    )
    .bind(address)
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE delivery_policy SET transfer_instructions='Isolated fixture'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO studio_credit_packages(id,name,credits,price_cents,expires_days,enabled,configured_by)
        VALUES($1,'Sample',5,1000,30,true,$2)")
        .bind(package).bind(user).execute(&pool).await.unwrap();
    let choice = || Selection {
        package,
        billing: address,
        promo_code: None,
    };
    let mut tx = pool.begin().await.unwrap();
    assert!(quote(&mut tx, user, choice(), false).await.is_err());
    tx.rollback().await.unwrap();
    sqlx::query("INSERT INTO studio_service_tax_rules(province,basis_points) VALUES('ON',1300)")
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let review = quote(&mut tx, user, choice(), false).await.unwrap();
    assert_eq!(review.total_cents, 1130);
    let quote_version = version(&review).unwrap();
    tx.rollback().await.unwrap();
    let key = Uuid::new_v4();
    let input = || Confirm {
        key,
        quote_version: quote_version.clone(),
        choice: choice(),
    };
    let (one, two) = tokio::join!(place(&pool, user, input()), place(&pool, user, input()));
    let order = one.unwrap();
    assert_eq!(two.unwrap(), order);
    let allowance = |db: PgPool| async move {
        let mut tx = db.begin().await.unwrap();
        cost::allowance(&mut tx, user).await.unwrap()
    };
    assert_eq!(allowance(pool.clone()).await, (1, 0));
    let (one, two) = tokio::join!(
        orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None),
        orders::transition(&pool, order, orders::Action::ConfirmPayment, user, None)
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(allowance(pool.clone()).await, (1, 5));
    let mut tx = pool.begin().await.unwrap();
    assert!(hold_for_refund(&mut tx, order, 500).await.is_err());
    hold_for_refund(&mut tx, order, 1130).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(allowance(pool.clone()).await, (1, 0));
    let mut tx = pool.begin().await.unwrap();
    release_refund_hold(&mut tx, order).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(allowance(pool).await, (1, 5));
}

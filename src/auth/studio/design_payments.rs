use super::*;
use axum::extract::{Path, Query};
use serde::Serialize;
use sqlx::FromRow;

#[derive(Deserialize)]
pub(super) struct Fees {
    consultation: bool,
    fixed: bool,
    hours: i32,
    revisions: i32,
    deposit_cents: i64,
}

#[derive(FromRow)]
struct Rates {
    consultation_cents: i64,
    fixed_cents: Option<i64>,
    hourly_cents: i64,
    revision_cents: i64,
    minimum_cents: i64,
}

pub(super) async fn charges(tx: &mut Tx<'_>, fees: Fees) -> Result<(i64, i64, Value)> {
    if !(0..=1000).contains(&fees.hours)
        || !(0..=99).contains(&fees.revisions)
        || (fees.fixed && fees.hours > 0)
    {
        return Err(bad());
    }
    let r: Rates = sqlx::query_as(
        "SELECT consultation_cents,fixed_cents,hourly_cents,revision_cents,minimum_cents
        FROM studio_professional_policy FOR SHARE",
    )
    .fetch_one(&mut **tx)
    .await?;
    let consultation = if fees.consultation {
        r.consultation_cents
    } else {
        0
    };
    let fixed = if fees.fixed {
        r.fixed_cents.ok_or(bad())?
    } else {
        0
    };
    let hourly = r.hourly_cents * i64::from(fees.hours);
    let revisions = r.revision_cents * i64::from(fees.revisions);
    let base = consultation + fixed + hourly + revisions;
    let total = base.max(r.minimum_cents);
    if !(1..=100_000_000).contains(&total) || !(0..total).contains(&fees.deposit_cents) {
        return Err(bad());
    }
    Ok((
        total,
        fees.deposit_cents,
        json!({"consultation_cents":consultation,"fixed_cents":fixed,
        "hourly_cents":r.hourly_cents,"hours":fees.hours,"hourly_total_cents":hourly,"revision_cents":r.revision_cents,
        "revisions":fees.revisions,"revision_total_cents":revisions,"minimum_adjustment_cents":total-base,"deposit_cents":fees.deposit_cents}),
    ))
}

#[derive(FromRow)]
struct Accepted {
    title: String,
    amount_cents: i64,
    deposit_cents: i64,
    price_floor_cents: i64,
    active: bool,
}

#[derive(Deserialize)]
struct Selection {
    billing: Option<Uuid>,
    promo_code: Option<String>,
}

#[derive(Deserialize)]
struct Confirm {
    key: Uuid,
    #[serde(flatten)]
    choice: Selection,
    quote_version: String,
}

#[derive(Serialize)]
struct Terms {
    stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    promotion: Option<promotions::Applied>,
    title: String,
    quote_cents: i64,
    subtotal_cents: i64,
    tax_cents: i64,
    total_cents: i64,
    tax_basis_points: i32,
    quote_tax_cents: i64,
    billing: Value,
    instructions: String,
    hold_hours: i32,
}

#[derive(FromRow)]
struct Deposit {
    id: Uuid,
    status: String,
    tax_cents: i64,
    snapshot: String,
}
enum Review {
    Existing(Uuid),
    Terms(Box<Terms>),
}

async fn review(
    tx: &mut Tx<'_>,
    user: Uuid,
    quote: Uuid,
    choice: Selection,
    reserve: bool,
) -> Result<Review> {
    let accepted:Accepted=sqlx::query_as("SELECT coalesce(q.snapshot->>'title',p.title) AS title,q.amount_cents,q.deposit_cents,q.price_floor_cents,q.expires_at>now() AS active
        FROM studio_quotes q JOIN studio_service_requests r ON r.id=q.request_id
        JOIN studio_projects p ON p.id=r.project_id JOIN studio_quote_decisions d ON d.quote_id=q.id
        WHERE q.id=$1 AND p.user_id=$2 AND p.state<>'deleted' AND r.kind='professional'
          AND (r.state='accepted' OR (q.extra_revision_units IS NOT NULL AND r.state<>'declined'))
          AND d.decision='accepted' AND q.amount_cents>0 FOR SHARE OF r")
        .bind(quote).bind(user).fetch_optional(&mut **tx).await?.ok_or(MISSING)?;
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM commerce_orders WHERE studio_quote_id=$1
        AND design_stage IN ('full','balance') AND status NOT IN ('cancelled','expired')",
    )
    .bind(quote)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(order) = existing {
        return Ok(Review::Existing(order));
    }
    let deposit:Option<Deposit>=sqlx::query_as("SELECT id,status,tax_cents,design_snapshot::text AS snapshot FROM commerce_orders
        WHERE studio_quote_id=$1 AND design_stage='deposit' AND status NOT IN ('cancelled','expired') FOR SHARE")
        .bind(quote).fetch_optional(&mut **tx).await?;
    let (stage, mut subtotal, mut tax, basis, mut full_tax, billing_snapshot) =
        if let Some(deposit) = deposit {
            if deposit.status != "paid" {
                return Ok(Review::Existing(deposit.id));
            }
            let reversed: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM commerce_refunds WHERE order_id=$1
            AND status NOT IN ('failed','canceled'))",
            )
            .bind(deposit.id)
            .fetch_one(&mut **tx)
            .await?;
            if reversed {
                return Err(CHANGED);
            }
            let snap = parse(&deposit.snapshot)?;
            let full = snap["quote_tax_cents"].as_i64().ok_or(CHANGED)?;
            let basis = snap["tax_basis_points"].as_i64().ok_or(CHANGED)? as i32;
            (
                "balance",
                accepted.amount_cents - accepted.deposit_cents,
                full - deposit.tax_cents,
                basis,
                full,
                snap["billing"].clone(),
            )
        } else {
            if !accepted.active {
                return Err(CHANGED);
            }
            let addr = addresses::address(tx, user, choice.billing.ok_or_else(bad)?).await?;
            let basis: i32 = sqlx::query_scalar(
                "SELECT basis_points FROM studio_service_tax_rules
            WHERE service='design' AND province=$1::ca_province FOR SHARE",
            )
            .bind(&addr.province)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(Error(
                StatusCode::CONFLICT,
                "Professional design tax has not been reviewed for this billing province",
            ))?;
            let full = (accepted.amount_cents * i64::from(basis) + 5000) / 10000;
            let (stage, subtotal) = if accepted.deposit_cents > 0 {
                ("deposit", accepted.deposit_cents)
            } else {
                ("full", accepted.amount_cents)
            };
            (
                stage,
                subtotal,
                (subtotal * i64::from(basis) + 5000) / 10000,
                basis,
                full,
                json!(addr),
            )
        };
    let (instructions, hold_hours): (String, i32) =
        sqlx::query_as("SELECT transfer_instructions,hold_hours FROM delivery_policy FOR SHARE")
            .fetch_one(&mut **tx)
            .await?;
    if instructions.trim().is_empty() {
        return Err(UNAVAILABLE);
    }
    if stage == "deposit"
        && choice
            .promo_code
            .as_deref()
            .is_some_and(|code| !code.trim().is_empty())
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Apply a design promotion when reviewing the final payment",
        ));
    }
    let promotion = promotions::review_service_price(
        tx,
        user,
        promotions::Service::Design,
        choice.promo_code.as_deref(),
        promotions::ServicePrice {
            subtotal,
            floor: (accepted.price_floor_cents - accepted.deposit_cents).max(0),
            membership_discount: false,
        },
        reserve,
    )
    .await?;
    if let Some(value) = promotion.as_ref() {
        let deposit_tax = full_tax - tax;
        subtotal -= value.discount_cents;
        full_tax =
            ((accepted.amount_cents - value.discount_cents) * i64::from(basis) + 5000) / 10000;
        tax = full_tax - deposit_tax;
    }
    Ok(Review::Terms(Box::new(Terms {
        stage,
        promotion,
        title: accepted.title,
        quote_cents: accepted.amount_cents,
        subtotal_cents: subtotal,
        tax_cents: tax,
        total_cents: subtotal + tax,
        tax_basis_points: basis,
        quote_tax_cents: full_tax,
        billing: billing_snapshot,
        instructions,
        hold_hours,
    })))
}

fn version(terms: &Terms) -> Result<String> {
    Ok(digest(&encode(terms)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(choice): Query<Selection>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    match review(&mut tx, user, id, choice, false).await? {
        Review::Existing(id) => Ok(private(json!({"order_id":id}))),
        Review::Terms(terms) => Ok(private(
            json!({"terms":terms,"quote_version":version(&terms)?,"currency":"CAD"}),
        )),
    }
}

async fn place(db: &PgPool, user: Uuid, quote: Uuid, input: Confirm) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let prior: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT id,studio_quote_id,delivery_method FROM commerce_orders
        WHERE user_id=$1 AND checkout_key=$2",
    )
    .bind(user)
    .bind(input.key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, source, channel)) = prior {
        return if source == Some(quote) && channel == "studio_design" {
            Ok(id)
        } else {
            Err(CHANGED)
        };
    }
    let terms = match review(&mut tx, user, quote, input.choice, true).await? {
        Review::Existing(id) => return Ok(id),
        Review::Terms(terms) => terms,
    };
    if input.quote_version != version(&terms)? {
        return Err(CHANGED);
    }
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,studio_quote_id,payment_method,delivery_method,currency,
        subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at,design_stage,design_snapshot)
        VALUES($1,$2,$3,$4,'bank_transfer','studio_design','CAD',$5,$6,$7,1,$8,'',$9,now()+make_interval(hours=>$10),$11,$12::jsonb)")
        .bind(id).bind(user).bind(input.key).bind(quote).bind(terms.subtotal_cents).bind(terms.tax_cents)
        .bind(terms.total_cents).bind(terms.tax_basis_points).bind(&terms.instructions).bind(terms.hold_hours)
        .bind(terms.stage).bind(encode(&terms)?).execute(&mut *tx).await?;
    let line = json!({"name":format!("Professional design {} — {}",terms.stage,terms.title),"made_to_order":false,"studio_quote":quote});
    sqlx::query("INSERT INTO commerce_order_lines(id,order_id,origin,quantity,unit_cents,stock_reserved,specification)
        VALUES($1,$2,'studio_design',1,$3,false,$4::jsonb)")
        .bind(Uuid::new_v4()).bind(id).bind(terms.subtotal_cents).bind(encode(&line)?).execute(&mut *tx).await?;
    promotions::record_redemption(&mut tx, user, id, terms.promotion.as_ref()).await?;
    crate::auth::payments::eligibility::require(&mut tx, id, None).await?;
    if terms.total_cents == 0 {
        orders::set_status(&mut tx, id, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(id)
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(quote): Path<Uuid>,
    Json(input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    Ok(private(json!({"id":place(&db,user,quote,input).await?})))
}

pub(in crate::auth) async fn check_deposit_refund(
    tx: &mut Tx<'_>,
    order: Uuid,
    amount: i64,
) -> Result<()> {
    let deposit: Option<(Uuid, i64)> = sqlx::query_as(
        "SELECT studio_quote_id,total_cents FROM commerce_orders
        WHERE id=$1 AND design_stage='deposit'",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((quote, total)) = deposit {
        let balance: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM commerce_orders WHERE studio_quote_id=$1
            AND design_stage='balance' AND status NOT IN ('expired','cancelled'))",
        )
        .bind(quote)
        .fetch_one(&mut **tx)
        .await?;
        if amount != total || balance {
            return Err(Error(
                StatusCode::CONFLICT,
                "Refund a design deposit in full before a balance order is placed",
            ));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct TaxScope {
    scope: Option<String>,
}
impl TaxScope {
    fn service(&self) -> Result<&str> {
        match self.scope.as_deref() {
            None | Some("design") => Ok("design"),
            Some("digital") => Ok("digital"),
            _ => Err(bad()),
        }
    }
}

#[derive(Deserialize)]
struct TaxRule {
    province: String,
    basis_points: i32,
}

async fn taxes(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(scope): Query<TaxScope>,
) -> Result<Response> {
    staff::permission(&db, &h, "studio.configure").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(t)-'service' ORDER BY province),'[]')::text
       FROM studio_service_tax_rules t WHERE service=$1",
    )
    .bind(scope.service()?)
    .fetch_one(&db)
    .await?;
    Ok(private(parse(&raw)?))
}

async fn save_tax(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(scope): Query<TaxScope>,
    Json(rule): Json<TaxRule>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    if !addresses::province(&rule.province) || !(0..=3000).contains(&rule.basis_points) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO studio_service_tax_rules(service,province,basis_points) VALUES($1,$2::ca_province,$3)
      ON CONFLICT(service,province) DO UPDATE SET basis_points=excluded.basis_points")
      .bind(scope.service()?).bind(&rule.province).bind(rule.basis_points).execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "studio.design.tax",
        json!({"service":scope.service()?,"province":rule.province,"basis_points":rule.basis_points}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/quotes/{id}/design", get(preview).post(confirm))
        .route("/api/admin/studio/design-taxes", get(taxes).post(save_tax))
}

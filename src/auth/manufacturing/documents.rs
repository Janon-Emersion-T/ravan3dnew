use super::*;
use crate::auth::commercial_documents::{Identity, cad, next_number, pdf_attachment, render_pdf};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

type Tx<'a> = Transaction<'a, Postgres>;

#[derive(FromRow, Serialize)]
struct PurchaseOrder {
    partner_id: Uuid,
    company: String,
    contact: String,
    email: String,
    location_address: String,
    payment_terms_days: i32,
    quantity: i32,
    instruction: String,
    destination: String,
    state: String,
    issued_at: DateTime<Utc>,
    estimated_completion: Option<DateTime<Utc>>,
    cost: Value,
    specification: Value,
}

async fn purchase_order(
    mut tx: Tx<'_>,
    actor: Uuid,
    assignment: Uuid,
    partner: Option<Uuid>,
) -> Result<Response> {
    let terms: PurchaseOrder = sqlx::query_as(
        "SELECT p.id AS partner_id,coalesce(a.cost_snapshot->>'partner',p.company) AS company,p.contact,p.email,l.address AS location_address,
                coalesce((a.cost_snapshot->>'payment_terms_days')::integer,p.payment_terms_days) AS payment_terms_days,
                a.quantity,a.instruction,a.destination,a.state,a.issued_at,
                a.estimated_completion,a.cost_snapshot AS cost,
                jsonb_build_object('name',r.specification->'name',
                    'width_mm',coalesce(q.snapshot#>'{specification,width_mm}',product.spec->'width_mm'),
                    'depth_mm',coalesce(q.snapshot#>'{specification,depth_mm}',product.spec->'depth_mm'),
                    'height_mm',coalesce(q.snapshot#>'{specification,height_mm}',product.spec->'height_mm'),
                    'approved_weight_g',coalesce(s.snapshot->'approved_weight_g',r.specification->'approved_weight_g')) AS specification
         FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id
         JOIN manufacturing_partner_offers o ON o.id=a.offer_id JOIN manufacturing_partners p ON p.id=o.partner_id
         JOIN manufacturing_partner_locations l ON l.id=o.location_id
         LEFT JOIN manufacturing_approved_quotes q ON q.request_id=a.cost_approval_id
         JOIN commerce_order_lines line ON line.id=r.order_line_id
         LEFT JOIN commerce_quote_purchases purchase ON purchase.id=line.quote_purchase_id
         LEFT JOIN studio_quotes s ON s.id=purchase.studio_quote_id
         CROSS JOIN LATERAL (SELECT coalesce(r.specification->'specification',r.specification->'requested',r.specification) AS spec) product
         WHERE a.id=$1 AND ($2::uuid IS NULL OR (p.id=$2 AND a.channel='portal')) FOR UPDATE OF a",
    )
    .bind(assignment).bind(partner).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let saved: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT number,contents FROM commerce_documents WHERE assignment_id=$1 AND partner_id=$2",
    )
    .bind(assignment)
    .bind(terms.partner_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((number, pdf)) = saved {
        return Ok(pdf_attachment(&number, pdf));
    }
    if matches!(terms.state.as_str(), "rejected" | "cancelled") {
        return Err(MISSING);
    }
    let identity = identity(&mut tx).await?;
    let kind = "purchase_order";
    let number = next_number(&mut tx, kind, &identity.purchase_order_prefix).await?;
    let pdf = render_pdf(
        "Manufacturing purchase order",
        &number,
        &identity,
        purchase_rows(assignment, &terms)?,
    )?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_documents(id,partner_id,assignment_id,kind,number,created_at,snapshot,contents)
        VALUES($1,$2,$3,$4,$5,now(),$6,$7)")
        .bind(id).bind(terms.partner_id).bind(assignment).bind(kind).bind(&number)
        .bind(json!({"identity":identity,"terms":terms})).bind(&pdf).execute(&mut *tx).await?;
    audit(&mut tx, actor, id, terms.partner_id, kind).await?;
    tx.commit().await?;
    Ok(pdf_attachment(&number, pdf))
}

fn purchase_rows(assignment: Uuid, terms: &PurchaseOrder) -> Result<Vec<String>> {
    let mut rows = vec![
        String::new(),
        format!("Assignment {assignment}"),
        format!("Issued {} UTC", terms.issued_at.format("%Y-%m-%d")),
        format!("Partner {}", terms.company),
        terms.contact.clone(),
        terms.email.clone(),
        terms.location_address.clone(),
        format!("Payment terms {} days", terms.payment_terms_days),
        String::new(),
        format!("Approved quantity {}", terms.quantity),
        format!(
            "Destination {}",
            match terms.destination.as_str() {
                "direct" => "Direct shipment",
                "collection" => "Collection",
                _ => "Ravan3D",
            }
        ),
    ];
    if let Some(estimate) = terms.estimated_completion {
        rows.push(format!(
            "Expected completion {} UTC",
            estimate.format("%Y-%m-%d")
        ));
    } else if let Some(days) = terms.cost["turnaround_days"].as_u64()
        && let Some(estimate) = terms.issued_at.checked_add_days(Days::new(days))
    {
        rows.push(format!(
            "Expected completion {} UTC (offer lead time)",
            estimate.format("%Y-%m-%d")
        ));
    }
    if let Some(name) = terms.specification["name"].as_str() {
        rows.push(format!("Product {name}"));
    }
    for (key, label) in [
        ("technology", "Technology"),
        ("material", "Material"),
        ("color", "Colour"),
        ("finish", "Finish"),
    ] {
        if let Some(value) = terms.cost[key].as_str().filter(|value| !value.is_empty()) {
            rows.push(format!("{label} {value}"));
        }
    }
    for (key, label) in [
        ("width_mm", "Width (mm)"),
        ("depth_mm", "Depth (mm)"),
        ("height_mm", "Height (mm)"),
        ("approved_weight_g", "Approved unit weight (g)"),
    ] {
        let value = &terms.specification[key];
        if value.is_number()
            || value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_number))
        {
            rows.push(format!("{label} {value}"));
        }
    }
    rows.push(String::new());
    for (key, label) in [
        ("unit_cents", "Approved unit cost"),
        ("setup_cents", "Setup"),
        ("shipping_cents", "Shipping"),
        ("total_cents", "Approved cost total"),
    ] {
        let amount = terms.cost[key].as_i64().ok_or(Error(
            StatusCode::CONFLICT,
            "Approved manufacturing costs are unavailable",
        ))?;
        rows.push(format!("{label} {}", cad(amount)));
    }
    if !terms.instruction.is_empty() {
        rows.extend([String::new(), "Manufacturing instructions".into()]);
        rows.extend(terms.instruction.lines().map(str::to_owned));
    }
    Ok(rows)
}

#[derive(Deserialize, Serialize)]
struct Period {
    start: NaiveDate,
    end: NaiveDate,
}

#[derive(Deserialize, Serialize)]
struct LedgerEntry {
    date: NaiveDate,
    description: String,
    amount: i64,
}

#[derive(FromRow, Serialize)]
struct ClosingBalance {
    opening: i64,
    closing: i64,
    outstanding: i64,
    credits: i64,
    entries: Value,
}

async fn statement(mut tx: Tx<'_>, actor: Uuid, partner: Uuid, period: Period) -> Result<Response> {
    if period.start > period.end
        || period.end > Utc::now().date_naive()
        || (period.end - period.start).num_days() > 365
    {
        return Err(bad());
    }
    let company: String =
        sqlx::query_scalar("SELECT company FROM manufacturing_partners WHERE id=$1 FOR UPDATE")
            .bind(partner)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    let saved: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT number,contents FROM commerce_documents
        WHERE partner_id=$1 AND kind='partner_statement' AND period_start=$2 AND period_end=$3",
    )
    .bind(partner)
    .bind(period.start)
    .bind(period.end)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((number, pdf)) = saved {
        return Ok(pdf_attachment(&number, pdf));
    }
    let ledger: ClosingBalance = sqlx::query_as(include_str!("statement.sql"))
        .bind(partner)
        .bind(period.start)
        .bind(period.end)
        .fetch_one(&mut *tx)
        .await?;
    let entries: Vec<LedgerEntry> =
        serde_json::from_value(ledger.entries.clone()).map_err(|_| bad())?;
    if entries.len() > 1000 {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a shorter statement period",
        ));
    }
    let mut rows = vec![
        String::new(),
        company,
        format!("Period {} to {} (UTC)", period.start, period.end),
        format!("Issued {} UTC", Utc::now().format("%Y-%m-%d %H:%M")),
        format!("Opening balance {}", cad(ledger.opening)),
        String::new(),
    ];
    for entry in entries {
        rows.push(format!(
            "{} · {} · {}",
            entry.date,
            entry.description,
            cad(entry.amount)
        ));
    }
    rows.extend([
        String::new(),
        format!("Outstanding invoices {}", cad(ledger.outstanding)),
        format!("Available credits {}", cad(ledger.credits)),
        format!("Closing balance {}", cad(ledger.closing)),
    ]);
    let kind = "partner_statement";
    let identity = identity(&mut tx).await?;
    let number = next_number(&mut tx, kind, &identity.partner_statement_prefix).await?;
    let pdf = render_pdf("Partner financial statement", &number, &identity, rows)?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_documents(id,partner_id,period_start,period_end,kind,number,created_at,snapshot,contents)
        VALUES($1,$2,$3,$4,$5,$6,now(),$7,$8)")
        .bind(id).bind(partner).bind(period.start).bind(period.end).bind(kind).bind(&number)
        .bind(json!({"identity":identity,"period":period,"ledger":ledger})).bind(&pdf).execute(&mut *tx).await?;
    audit(&mut tx, actor, id, partner, kind).await?;
    tx.commit().await?;
    Ok(pdf_attachment(&number, pdf))
}

async fn identity(tx: &mut Tx<'_>) -> Result<Identity> {
    Ok(sqlx::query_as("SELECT * FROM commerce_document_identity")
        .fetch_one(&mut **tx)
        .await?)
}

async fn audit(tx: &mut Tx<'_>, actor: Uuid, id: Uuid, partner: Uuid, kind: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.documents.issued',
        jsonb_build_object('document',$2::uuid,'partner',$3::uuid,'kind',$4::text))",
    )
    .bind(actor)
    .bind(id)
    .bind(partner)
    .bind(kind)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn staff_purchase_order(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "manufacturing.assign").await?;
    purchase_order(db.begin().await?, actor, assignment, None).await
}

async fn partner_purchase_order(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    purchase_order(tx, actor, assignment, Some(partner)).await
}

async fn staff_statement(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
    Json(period): Json<Period>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "manufacturing.finance.manage").await?;
    statement(db.begin().await?, actor, partner, period).await
}

async fn partner_statement(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(period): Json<Period>,
) -> Result<Response> {
    origin(&h)?;
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    statement(tx, actor, partner, period).await
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/purchase-order",
            post(staff_purchase_order),
        )
        .route(
            "/api/manufacturing/partner/assignments/{assignment}/purchase-order",
            post(partner_purchase_order),
        )
        .route(
            "/api/admin/manufacturing/partners/{partner}/finance/statement",
            post(staff_statement),
        )
        .route(
            "/api/manufacturing/partner/finance/statement",
            post(partner_statement),
        )
}

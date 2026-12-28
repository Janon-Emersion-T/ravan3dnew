use super::*;
use axum::extract::Path;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

const CONFIGURE: &str = "documents.configure";

#[derive(Clone, Deserialize, FromRow, Serialize)]
pub(super) struct Identity {
    revision: i64,
    business_name: String,
    address: String,
    registration: String,
    tax_number: String,
    accent: String,
    invoice_prefix: String,
    receipt_prefix: String,
    refund_prefix: String,
    credit_prefix: String,
    quotation_prefix: String,
    pub(super) purchase_order_prefix: String,
    pub(super) partner_statement_prefix: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Invoice,
    Receipt,
    RefundConfirmation,
    CreditNote,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Invoice => "invoice",
            Self::Receipt => "receipt",
            Self::RefundConfirmation => "refund_confirmation",
            Self::CreditNote => "credit_note",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Invoice => "Invoice",
            Self::Receipt => "Receipt",
            Self::RefundConfirmation => "Refund confirmation",
            Self::CreditNote => "Credit note",
        }
    }

    fn prefix(self, identity: &Identity) -> &str {
        match self {
            Self::Invoice => &identity.invoice_prefix,
            Self::Receipt => &identity.receipt_prefix,
            Self::RefundConfirmation => &identity.refund_prefix,
            Self::CreditNote => &identity.credit_prefix,
        }
    }

    fn is_refund(self) -> bool {
        matches!(self, Self::RefundConfirmation | Self::CreditNote)
    }
}

#[derive(Deserialize)]
struct Issue {
    kind: Kind,
    refund_id: Option<Uuid>,
}

#[derive(FromRow, Serialize)]
struct Lines {
    name: String,
    quantity: i32,
    unit_cents: i64,
}

#[derive(FromRow, Serialize)]
struct Sale {
    display_name: String,
    email: String,
    billing: Option<Value>,
    subtotal_cents: i64,
    shipping_cents: i64,
    tax_cents: i64,
    total_cents: i64,
    payment_method: String,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(FromRow, Serialize)]
struct Refund {
    amount_cents: i64,
    updated_at: DateTime<Utc>,
}

pub(super) fn cad(cents: i64) -> String {
    let magnitude = cents.unsigned_abs();
    let sign = if cents < 0 { "-" } else { "" };
    format!("CAD {sign}{}.{:02}", magnitude / 100, magnitude % 100)
}

#[derive(Serialize)]
struct Snapshot {
    identity: Identity,
    sale: Sale,
    lines: Vec<Lines>,
    refund: Option<Refund>,
}

const FONT_DATA: &[u8] = include_bytes!("../../assets/document-fonts/NotoSans.ttf");
const BODY_SIZE: f32 = 11.0;

fn render(
    kind: Kind,
    number: &str,
    created: DateTime<Utc>,
    order: Uuid,
    snapshot: &Snapshot,
) -> Result<Vec<u8>> {
    let identity = &snapshot.identity;
    let sale = &snapshot.sale;
    let address = sale.billing.as_ref();
    let recipient = address
        .and_then(|value| value["recipient"].as_str())
        .unwrap_or(&sale.display_name);
    let mut rows = vec![
        String::new(),
        format!("Issued {} UTC", created.format("%Y-%m-%d")),
        format!("Order {order}"),
        format!("Order date {} UTC", sale.created_at.format("%Y-%m-%d")),
        format!("Customer {recipient}"),
        sale.email.clone(),
    ];
    if let Some(address) = address {
        rows.extend(
            ["line1", "line2", "city", "province", "postal_code"]
                .into_iter()
                .filter_map(|key| address[key].as_str())
                .filter(|line| !line.is_empty())
                .map(str::to_owned),
        );
    }
    let method = match sale.payment_method.as_str() {
        "cash_on_collection" => "Cash on collection",
        "bank_transfer" => "Bank transfer",
        "stripe" => "Stripe",
        method => method,
    };
    rows.extend([format!("Payment method {method}"), String::new()]);
    if let Some(refund) = &snapshot.refund {
        rows.extend([
            format!(
                "Refund confirmed {} UTC",
                refund.updated_at.format("%Y-%m-%d")
            ),
            format!("Amount refunded {}", cad(refund.amount_cents)),
        ]);
    } else {
        let mut items_total = 0;
        for line in &snapshot.lines {
            let amount = line.unit_cents * i64::from(line.quantity);
            items_total += amount;
            rows.extend([
                line.name.clone(),
                format!(
                    "{} × {}   ·   {}",
                    line.quantity,
                    cad(line.unit_cents),
                    cad(amount)
                ),
                String::new(),
            ]);
        }
        if items_total > sale.subtotal_cents {
            rows.push(format!(
                "Discount {}",
                cad(sale.subtotal_cents - items_total)
            ));
        }
        rows.extend([
            format!("Subtotal {}", cad(sale.subtotal_cents)),
            format!("Shipping {}", cad(sale.shipping_cents)),
            format!("Tax {}", cad(sale.tax_cents)),
        ]);
        rows.push(format!("Total {}", cad(sale.total_cents)));
    }
    render_pdf(kind.title(), number, identity, rows)
}

pub(super) fn render_pdf(
    title: &str,
    number: &str,
    identity: &Identity,
    body: Vec<String>,
) -> Result<Vec<u8>> {
    use krilla::{
        Document,
        color::rgb,
        geom::Point,
        num::NormalizedF32,
        page::PageSettings,
        paint::Fill,
        text::{Font, TextDirection},
    };
    use std::sync::LazyLock;

    static FONT: LazyLock<Font> =
        LazyLock::new(|| Font::new(FONT_DATA.into(), 0).expect("bundled Noto Sans"));
    let mut rows = vec![identity.business_name.clone()];
    rows.extend(identity.address.lines().map(str::to_owned));
    if !identity.registration.is_empty() {
        rows.push(format!("Business registration {}", identity.registration));
    }
    if !identity.tax_number.is_empty() {
        rows.push(format!("Tax registration {}", identity.tax_number));
    }
    rows.extend(body);
    let rows: Vec<_> = rows.iter().flat_map(|row| wrap(row)).collect();
    let accent =
        u32::from_str_radix(identity.accent.trim_start_matches('#'), 16).unwrap_or(0x2a584c);
    let mut document = Document::new();
    for (index, lines) in rows.chunks(39).enumerate() {
        let mut page = document.start_page_with(PageSettings::from_wh(612.0, 792.0).unwrap());
        let mut surface = page.surface();
        surface.set_fill(Some(Fill {
            paint: rgb::Color::new((accent >> 16) as u8, (accent >> 8) as u8, accent as u8).into(),
            opacity: NormalizedF32::new(1.0).unwrap(),
            rule: Default::default(),
        }));
        surface.draw_text(
            Point::from_xy(48.0, 55.0),
            FONT.clone(),
            24.0,
            title,
            false,
            TextDirection::Auto,
        );
        surface.set_fill(None);
        let header = format!(
            "{number}   ·   Page {} of {}",
            index + 1,
            rows.len().div_ceil(39)
        );
        for (row, text) in std::iter::once(header.as_str())
            .chain(lines.iter().map(String::as_str))
            .enumerate()
        {
            surface.draw_text(
                Point::from_xy(48.0, 80.0 + 17.0 * row as f32),
                FONT.clone(),
                BODY_SIZE,
                text,
                false,
                TextDirection::Auto,
            );
        }
        surface.finish();
        page.finish();
    }
    document.finish().map_err(|_| {
        Error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Unable to render financial document",
        )
    })
}

fn wrap(text: &str) -> Vec<String> {
    static FACE: std::sync::LazyLock<ttf_parser::Face<'static>> = std::sync::LazyLock::new(|| {
        ttf_parser::Face::parse(FONT_DATA, 0).expect("bundled Noto Sans")
    });
    let units_per_em = f32::from(FACE.units_per_em());
    let width = |ch| {
        FACE.glyph_index(ch)
            .and_then(|glyph| FACE.glyph_hor_advance(glyph))
            .map_or(BODY_SIZE, |advance| {
                f32::from(advance) * BODY_SIZE / units_per_em
            })
    };
    const LINE_WIDTH: f32 = 500.0;
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut occupied = 0.0;
    for word in text.split_whitespace() {
        let word_width: f32 = word.chars().map(width).sum();
        if !line.is_empty() && occupied + word_width + width(' ') > LINE_WIDTH {
            lines.push(std::mem::take(&mut line));
            occupied = 0.0;
        }
        if !line.is_empty() {
            line.push(' ');
            occupied += width(' ');
        }
        for ch in word.chars() {
            let advance = width(ch);
            if occupied + advance > LINE_WIDTH {
                lines.push(std::mem::take(&mut line));
                occupied = 0.0;
            }
            line.push(ch);
            occupied += advance;
        }
    }
    lines.push(line);
    lines
}

async fn issue(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(input): Json<Issue>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    if input.refund_id.is_some() != input.kind.is_refund() {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let sale:Sale=sqlx::query_as(
        "SELECT u.display_name,u.email,o.subtotal_cents,o.shipping_cents,o.tax_cents,o.total_cents,
            o.payment_method,o.status,o.created_at,
            coalesce(o.delivery_snapshot->'billing_address',o.design_snapshot->'billing',p.billing_snapshot,d.billing_snapshot) AS billing
         FROM commerce_orders o JOIN users u ON u.id=o.user_id
         LEFT JOIN studio_credit_purchases p ON p.order_id=o.id
         LEFT JOIN LATERAL (SELECT billing_snapshot FROM studio_digital_sales WHERE order_id=o.id
             ORDER BY order_line_id LIMIT 1) d ON true
         WHERE o.id=$1 AND o.user_id=$2 FOR UPDATE OF o",
    )
    .bind(order).bind(user).fetch_optional(&mut *tx).await?.ok_or_else(unavailable)?;
    if !matches!(sale.status.as_str(), "paid" | "fulfilled") {
        return Err(unavailable());
    }
    let key = input.kind.key();
    let previous:Option<Uuid>=sqlx::query_scalar(
        "SELECT id FROM commerce_documents WHERE order_id=$1 AND kind=$2 AND refund_id IS NOT DISTINCT FROM $3",
    )
    .bind(order).bind(key).bind(input.refund_id).fetch_optional(&mut *tx).await?;
    if let Some(id) = previous {
        return Ok(delivery::private(json!({"id":id})));
    }
    let refund: Option<Refund> = if let Some(id) = input.refund_id {
        Some(sqlx::query_as("SELECT amount_cents,updated_at FROM commerce_refunds WHERE id=$1 AND order_id=$2 AND status='succeeded'")
            .bind(id).bind(order).fetch_optional(&mut *tx).await?.ok_or_else(unavailable)?)
    } else {
        None
    };
    let identity: Identity = sqlx::query_as("SELECT * FROM commerce_document_identity")
        .fetch_one(&mut *tx)
        .await?;
    let number = next_number(&mut tx, key, input.kind.prefix(&identity)).await?;
    let items: Vec<Lines> = sqlx::query_as(
        "SELECT coalesce(specification->>'name',origin) AS name,quantity,unit_cents
         FROM commerce_order_lines WHERE order_id=$1 ORDER BY id",
    )
    .bind(order)
    .fetch_all(&mut *tx)
    .await?;
    let id = Uuid::new_v4();
    let created = Utc::now();
    let snapshot = Snapshot {
        identity,
        sale,
        lines: items,
        refund,
    };
    let pdf = render(input.kind, &number, created, order, &snapshot)?;
    sqlx::query("INSERT INTO commerce_documents(id,order_id,refund_id,kind,number,created_at,snapshot,contents)
        VALUES($1,$2,$3,$4,$5,$6,$7::jsonb,$8)")
        .bind(id).bind(order).bind(input.refund_id).bind(key).bind(number).bind(created)
        .bind(sqlx::types::Json(snapshot)).bind(pdf).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.documents.issued',
        jsonb_build_object('document',$2::uuid,'order',$3::uuid,'kind',$4::text))",
    )
    .bind(user)
    .bind(id)
    .bind(order)
    .bind(key)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(json!({"id":id})))
}

fn unavailable() -> Error {
    Error(StatusCode::NOT_FOUND, "Financial document unavailable")
}

pub(super) async fn next_number(
    tx: &mut Transaction<'_, Postgres>,
    kind: &str,
    prefix: &str,
) -> Result<String> {
    let sequence:i64=sqlx::query_scalar("UPDATE commerce_document_numbering SET next_number=next_number+1 WHERE kind=$1 RETURNING next_number-1")
        .bind(kind).fetch_one(&mut **tx).await?;
    Ok(format!("{prefix}-{sequence:06}"))
}

async fn download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let (number,pdf):(String,Vec<u8>)=sqlx::query_as(
        "SELECT d.number,d.contents FROM commerce_documents d JOIN commerce_orders o ON o.id=d.order_id
         WHERE d.id=$1 AND d.order_id=$2 AND o.user_id=$3",
    )
    .bind(id).bind(order).bind(user).fetch_optional(&db).await?.ok_or_else(unavailable)?;
    Ok(pdf_attachment(&number, pdf))
}

pub(super) fn pdf_attachment(number: &str, pdf: Vec<u8>) -> Response {
    (
        [
            ("content-type", "application/pdf".to_owned()),
            (
                "content-disposition",
                format!("attachment; filename={number}.pdf"),
            ),
            ("cache-control", "private, no-store".to_owned()),
            ("x-content-type-options", "nosniff".to_owned()),
        ],
        pdf,
    )
        .into_response()
}

#[derive(FromRow, Serialize)]
struct Quotation {
    title: String,
    kind: String,
    display_name: String,
    email: String,
    note: String,
    amount_cents: i64,
    deposit_cents: i64,
    quantity: Option<i64>,
    fees: Option<Value>,
    quoted_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

async fn issue_quotation(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(quote): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let quotation: Quotation = sqlx::query_as(
        "SELECT coalesce(q.snapshot->>'title',p.title) AS title,r.kind,u.display_name,u.email,
                q.note,q.amount_cents,q.deposit_cents,(q.snapshot->>'quantity')::bigint AS quantity,
                q.snapshot->'fees' AS fees,q.created_at AS quoted_at,q.expires_at
         FROM studio_quotes q JOIN studio_service_requests r ON r.id=q.request_id
         JOIN studio_projects p ON p.id=r.project_id JOIN users u ON u.id=p.user_id
         WHERE q.id=$1 AND p.user_id=$2 AND p.state<>'deleted' FOR UPDATE OF q",
    )
    .bind(quote)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(unavailable)?;
    let previous: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM commerce_documents WHERE quote_id=$1")
            .bind(quote)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(id) = previous {
        return Ok(delivery::private(json!({"id":id})));
    }
    let identity: Identity = sqlx::query_as("SELECT * FROM commerce_document_identity")
        .fetch_one(&mut *tx)
        .await?;
    let number = next_number(&mut tx, "quotation", &identity.quotation_prefix).await?;
    let service = match quotation.kind.as_str() {
        "professional" => "Professional design",
        "manufacturing" => "Manufacturing",
        _ => return Err(unavailable()),
    };
    let mut rows = vec![
        String::new(),
        format!("Quote {quote}"),
        format!(
            "Quoted {} UTC",
            quotation.quoted_at.format("%Y-%m-%d %H:%M")
        ),
        format!(
            "Expires {} UTC",
            quotation.expires_at.format("%Y-%m-%d %H:%M")
        ),
        format!("Customer {}", quotation.display_name),
        quotation.email.clone(),
        String::new(),
        format!("{service} · {}", quotation.title),
    ];
    if let Some(quantity) = quotation
        .quantity
        .filter(|_| quotation.kind == "manufacturing")
    {
        rows.push(format!("Quantity {quantity}"));
    }
    rows.extend(quotation.note.lines().map(str::to_owned));
    if let Some(fees) = &quotation.fees {
        for (key, label) in [
            ("consultation_cents", "Consultation"),
            ("fixed_cents", "Fixed design fee"),
            ("hourly_total_cents", "Design hours"),
            ("revision_total_cents", "Revisions"),
            ("minimum_adjustment_cents", "Minimum fee adjustment"),
        ] {
            if let Some(amount) = fees[key].as_i64().filter(|amount| *amount > 0) {
                rows.push(format!("{label} {}", cad(amount)));
            }
        }
    }
    rows.push(format!("Quoted subtotal {}", cad(quotation.amount_cents)));
    if quotation.deposit_cents > 0 {
        rows.push(format!(
            "Deposit before tax {}",
            cad(quotation.deposit_cents)
        ));
    }
    rows.push("Applicable tax is calculated during checkout.".into());
    let pdf = render_pdf("Quotation", &number, &identity, rows)?;
    let id = Uuid::new_v4();
    let snapshot = json!({"identity":identity,"quotation":quotation});
    sqlx::query(
        "INSERT INTO commerce_documents(id,quote_id,kind,number,created_at,snapshot,contents)
        VALUES($1,$2,'quotation',$3,now(),$4,$5)",
    )
    .bind(id)
    .bind(quote)
    .bind(number)
    .bind(snapshot)
    .bind(pdf)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.documents.issued',
        jsonb_build_object('document',$2::uuid,'quote',$3::uuid,'kind','quotation'))",
    )
    .bind(user)
    .bind(id)
    .bind(quote)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(json!({"id":id})))
}

async fn download_quotation(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((quote, id)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let (number, pdf): (String,Vec<u8>) = sqlx::query_as(
        "SELECT d.number,d.contents FROM commerce_documents d JOIN studio_quotes q ON q.id=d.quote_id
         JOIN studio_service_requests r ON r.id=q.request_id JOIN studio_projects p ON p.id=r.project_id
         WHERE d.id=$1 AND d.quote_id=$2 AND p.user_id=$3 AND p.state<>'deleted'",
    )
    .bind(id).bind(quote).bind(user).fetch_optional(&db).await?.ok_or_else(unavailable)?;
    Ok(pdf_attachment(&number, pdf))
}

async fn settings(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, CONFIGURE).await?;
    let settings: Identity = sqlx::query_as("SELECT * FROM commerce_document_identity")
        .fetch_one(&db)
        .await?;
    Ok(delivery::private(json!(settings)))
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut input): Json<Identity>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, CONFIGURE).await?;
    input.business_name = addresses::clean(&input.business_name, 120, false)?;
    input.address = addresses::clean(&input.address, 260, true)?;
    input.registration = addresses::clean(&input.registration, 100, true)?;
    input.tax_number = addresses::clean(&input.tax_number, 100, true)?;
    if !input
        .accent
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(bad());
    }
    for prefix in [
        &input.invoice_prefix,
        &input.receipt_prefix,
        &input.refund_prefix,
        &input.credit_prefix,
        &input.quotation_prefix,
        &input.purchase_order_prefix,
        &input.partner_statement_prefix,
    ] {
        if !(1..=12).contains(&prefix.len())
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(bad());
        }
    }
    let mut tx = db.begin().await?;
    let changed=sqlx::query("UPDATE commerce_document_identity SET revision=revision+1,business_name=$2,address=$3,
        registration=$4,tax_number=$5,accent=$6,invoice_prefix=$7,receipt_prefix=$8,refund_prefix=$9,credit_prefix=$10,quotation_prefix=$11,
        purchase_order_prefix=$12,partner_statement_prefix=$13
        WHERE revision=$1")
        .bind(input.revision).bind(input.business_name).bind(input.address).bind(input.registration).bind(input.tax_number)
        .bind(input.accent).bind(input.invoice_prefix).bind(input.receipt_prefix).bind(input.refund_prefix).bind(input.credit_prefix)
        .bind(input.quotation_prefix)
        .bind(input.purchase_order_prefix).bind(input.partner_statement_prefix)
        .execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Reload the updated document settings",
        ));
    }
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'commerce.documents.settings')",
    )
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/orders/{order}/documents", post(issue))
        .route("/api/orders/{order}/documents/{id}", get(download))
        .route(
            "/api/studio/quotes/{quote}/documents",
            post(issue_quotation),
        )
        .route(
            "/api/studio/quotes/{quote}/documents/{id}",
            get(download_quotation),
        )
        .route(
            "/api/admin/commerce/documents/settings",
            get(settings).post(save),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_wrapping_preserves_an_email_and_splits_oversized_words() {
        let email = "d9160930-8937-41c2-94dc-d7742f2d824f@example.test";
        assert_eq!(wrap(email), [email]);
        let name = "É".repeat(180);
        let lines = wrap(&name);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), name);
        assert_eq!(cad(-1), "CAD -0.01");
    }
}

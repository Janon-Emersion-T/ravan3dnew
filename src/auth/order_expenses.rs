use super::*;
use axum::extract::{Path, Query};
use chrono::{NaiveDate, Utc};

pub(super) const PERMISSION: &str = "commerce.finance.cost.manage";
const MISSING: Error = Error(StatusCode::NOT_FOUND, "Order or expense unavailable");
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "An expense already uses this reference or reversal",
);
const PAGE_SIZE: i64 = 50;

#[derive(Deserialize)]
struct Posting {
    id: Uuid,
    kind: String,
    source_reference: String,
    amount_cents: i64,
    effective_on: NaiveDate,
    note: String,
    line_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct Reversal {
    id: Uuid,
    effective_on: NaiveDate,
    note: String,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    page: u32,
}

pub(super) fn text(input: &str, max: usize) -> Result<&str> {
    let value = input.trim();
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(bad());
    }
    Ok(value)
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Query(page): Query<Page>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    if page.page > 10000 {
        return Err(bad());
    }
    let rows: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('entries',(SELECT coalesce(jsonb_agg(to_jsonb(page) ORDER BY effective_on DESC,id),'[]') FROM (
            SELECT e.id,e.kind,e.source_reference,e.effective_on,e.amount_cents,e.note,e.reverses,e.line_id,
                   EXISTS(SELECT 1 FROM commerce_order_expenses r WHERE r.reverses=e.id) AS reversed
            FROM commerce_order_expenses e WHERE e.order_id=o.id
            ORDER BY e.effective_on DESC,e.id LIMIT $2 OFFSET $3) page),
            'totals',(SELECT coalesce(jsonb_object_agg(kind,cents),'{}') FROM (
                SELECT e.kind,sum(e.amount_cents)::text AS cents FROM commerce_order_expenses e
                WHERE e.order_id=o.id AND e.reverses IS NULL
                  AND NOT EXISTS(SELECT 1 FROM commerce_order_expenses r WHERE r.reverses=e.id)
                GROUP BY e.kind) totals),
            'lines',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'name',coalesce(l.specification->>'name',l.origin)) ORDER BY l.id),'[]')
                FROM commerce_order_lines l WHERE l.order_id=o.id))
         FROM commerce_orders o WHERE o.id=$1",
    )
    .bind(order).bind(PAGE_SIZE + 1).bind(i64::from(page.page)*PAGE_SIZE)
    .fetch_optional(&db).await?;
    let mut rows = rows.ok_or(MISSING)?;
    let entries = rows["entries"].as_array_mut().ok_or_else(bad)?;
    let more = entries.len() > PAGE_SIZE as usize;
    entries.truncate(PAGE_SIZE as usize);
    rows["more"] = json!(more);
    Ok(delivery::private(rows))
}

pub(super) fn expense_error(error: sqlx::Error) -> Error {
    if error
        .as_database_error()
        .is_some_and(|e| e.is_unique_violation())
    {
        CONFLICT
    } else {
        error.into()
    }
}

async fn record(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
    Json(input): Json<Posting>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, PERMISSION).await?;
    let reference = text(&input.source_reference, 140)?;
    let note = text(&input.note, 1000)?;
    if !matches!(
        input.kind.as_str(),
        "packaging" | "shipping" | "processing" | "design" | "other"
    ) || !(1..=100_000_000).contains(&input.amount_cents)
        || input.effective_on > Utc::now().date_naive()
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commerce_orders WHERE id=$1)")
            .bind(order)
            .fetch_one(&mut *tx)
            .await?;
    if !exists {
        return Err(MISSING);
    }
    if let Some(line) = input.line_id
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM commerce_order_lines WHERE order_id=$1 AND id=$2)",
        )
        .bind(order)
        .bind(line)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(MISSING);
    }
    let row = sqlx::query("INSERT INTO commerce_order_expenses(id,order_id,kind,source_reference,amount_cents,effective_on,note,actor,line_id)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
        .bind(input.id).bind(order).bind(&input.kind).bind(reference).bind(input.amount_cents).bind(input.effective_on)
        .bind(note).bind(actor).bind(input.line_id).execute(&mut *tx).await.map_err(expense_error)?;
    if row.rows_affected() == 0 {
        let matches: Option<bool> = sqlx::query_scalar("SELECT order_id=$2 AND kind=$3 AND source_reference=$4 AND amount_cents=$5 AND effective_on=$6 AND note=$7
            AND line_id IS NOT DISTINCT FROM $8 FROM commerce_order_expenses WHERE id=$1 AND reverses IS NULL")
            .bind(input.id).bind(order).bind(&input.kind).bind(reference).bind(input.amount_cents).bind(input.effective_on)
            .bind(note).bind(input.line_id).fetch_optional(&mut *tx).await?;
        return if matches == Some(true) {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    audit(&mut tx, actor, order, input.id, "commerce.expense.recorded").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reverse(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, original)): Path<(Uuid, Uuid)>,
    Json(input): Json<Reversal>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, PERMISSION).await?;
    let note = text(&input.note, 1000)?;
    let mut tx = db.begin().await?;
    let original_date: NaiveDate = sqlx::query_scalar("SELECT effective_on FROM commerce_order_expenses WHERE id=$1 AND order_id=$2 AND reverses IS NULL")
        .bind(original).bind(order).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if input.effective_on < original_date || input.effective_on > Utc::now().date_naive() {
        return Err(bad());
    }
    let row = sqlx::query("INSERT INTO commerce_order_expenses(id,order_id,kind,source_reference,amount_cents,effective_on,note,reverses,actor,line_id)
        SELECT $1,order_id,kind,source_reference,-amount_cents,$2,$3,id,$4,line_id FROM commerce_order_expenses WHERE id=$5
        ON CONFLICT DO NOTHING")
        .bind(input.id).bind(input.effective_on).bind(note).bind(actor).bind(original).execute(&mut *tx).await?;
    if row.rows_affected() == 0 {
        let matches: Option<bool> = sqlx::query_scalar("SELECT reverses=$2 AND effective_on=$3 AND note=$4 FROM commerce_order_expenses WHERE id=$1")
            .bind(input.id).bind(original).bind(input.effective_on).bind(note).fetch_optional(&mut *tx).await?;
        return if matches == Some(true) {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    audit(&mut tx, actor, order, input.id, "commerce.expense.reversed").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: Uuid,
    order: Uuid,
    entry: Uuid,
    event: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,$2,jsonb_build_object('order',$3::uuid,'expense',$4::uuid))")
        .bind(actor).bind(event).bind(order).bind(entry).execute(&mut **tx).await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/orders/{order}/expenses",
            get(list).post(record),
        )
        .route(
            "/api/admin/commerce/orders/{order}/expenses/{entry}/reverse",
            post(reverse),
        )
}

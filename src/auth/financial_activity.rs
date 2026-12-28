use super::*;
use axum::extract::Query;
use chrono::{NaiveDate, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

mod aging;
mod profit;

const PERMISSION: &str = "commerce.finance.report";
const PAGE_SIZE: i64 = 50;
const EXPORT_LIMIT: usize = 10000;

#[derive(Deserialize)]
struct Filters {
    start: NaiveDate,
    end: NaiveDate,
    kind: Option<String>,
    customer: Option<Uuid>,
    partner: Option<Uuid>,
    #[serde(default)]
    page: u32,
}

impl Filters {
    fn check(&self) -> Result<()> {
        if self.start > self.end
            || self.end > Utc::now().date_naive()
            || (self.end - self.start).num_days() > 365
            || self.page > 10000
            || self.kind.as_deref().is_some_and(|kind| {
                !matches!(
                    kind,
                    "sale"
                        | "refund"
                        | "discount"
                        | "manufacturing_expense"
                        | "provider_expense"
                        | "order_expense"
                )
            })
        {
            return Err(bad());
        }
        Ok(())
    }
}

#[derive(FromRow, Serialize)]
struct Activity {
    kind: String,
    stream: String,
    reference: String,
    occurred_at: chrono::DateTime<Utc>,
    customer_id: Option<Uuid>,
    partner_id: Option<Uuid>,
    currency: Option<String>,
    amount_micros: Option<String>,
    tax_micros: Option<String>,
    shipping_micros: Option<String>,
    date_basis: String,
}

async fn entries(
    db: &mut sqlx::PgConnection,
    filter: &Filters,
    limit: i64,
    offset: i64,
) -> Result<Vec<Activity>> {
    Ok(sqlx::query_as(
        "SELECT kind,stream,reference,occurred_at,customer_id,partner_id,currency,trunc(amount_micros)::text AS amount_micros,
                trunc(tax_micros)::text AS tax_micros,trunc(shipping_micros)::text AS shipping_micros,date_basis
         FROM commerce_financial_activity
         WHERE occurred_at >= ($1::date::timestamp AT TIME ZONE 'UTC')
           AND occurred_at < (($2::date+1)::timestamp AT TIME ZONE 'UTC')
           AND ($3::text IS NULL OR kind=$3) AND ($4::uuid IS NULL OR customer_id=$4)
           AND ($5::uuid IS NULL OR partner_id=$5)
         ORDER BY occurred_at DESC,kind,stream,reference LIMIT $6 OFFSET $7"
    ).bind(filter.start).bind(filter.end).bind(&filter.kind).bind(filter.customer).bind(filter.partner)
      .bind(limit).bind(offset).fetch_all(db).await?)
}

async fn report(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<Filters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    filter.check()?;
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let summary: Value = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY kind,stream,currency),'[]') FROM (
            SELECT kind,stream,currency,count(*) AS entries,count(*) FILTER(WHERE amount_micros IS NULL) AS unknown_count,
                trunc(sum(amount_micros))::text AS amount_micros,trunc(sum(tax_micros))::text AS tax_micros,
                trunc(sum(shipping_micros))::text AS shipping_micros
            FROM commerce_financial_activity
            WHERE occurred_at >= ($1::date::timestamp AT TIME ZONE 'UTC')
              AND occurred_at < (($2::date+1)::timestamp AT TIME ZONE 'UTC')
              AND ($3::text IS NULL OR kind=$3) AND ($4::uuid IS NULL OR customer_id=$4)
              AND ($5::uuid IS NULL OR partner_id=$5)
            GROUP BY kind,stream,currency
        ) t"
    ).bind(filter.start).bind(filter.end).bind(&filter.kind).bind(filter.customer).bind(filter.partner)
      .fetch_one(&mut *tx).await?;
    let mut rows = entries(
        &mut tx,
        &filter,
        PAGE_SIZE + 1,
        i64::from(filter.page) * PAGE_SIZE,
    )
    .await?;
    tx.commit().await?;
    let more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    Ok(delivery::private(
        json!({"summary":summary,"entries":rows,"more":more}),
    ))
}

fn csv_field(value: &str) -> String {
    let prefix = if value.starts_with(['=', '+', '@', '-', '\t', '\r', '\n']) {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}

async fn export(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<Filters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    filter.check()?;
    let mut connection = db.acquire().await?;
    let rows = entries(&mut connection, &filter, EXPORT_LIMIT as i64 + 1, 0).await?;
    if rows.len() > EXPORT_LIMIT {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a narrower financial export range",
        ));
    }
    let mut csv = String::from(
        "recorded_at_utc,kind,stream,reference,customer_id,partner_id,currency,amount_micros,tax_micros,shipping_micros,date_basis\r\n",
    );
    for row in rows {
        let fields = [
            csv_field(&row.occurred_at.to_rfc3339()),
            csv_field(&row.kind),
            csv_field(&row.stream),
            csv_field(&row.reference),
            row.customer_id.map(|id| id.to_string()).unwrap_or_default(),
            row.partner_id.map(|id| id.to_string()).unwrap_or_default(),
            csv_field(row.currency.as_deref().unwrap_or_default()),
            row.amount_micros.unwrap_or_default(),
            row.tax_micros.unwrap_or_default(),
            row.shipping_micros.unwrap_or_default(),
            csv_field(&row.date_basis),
        ];
        csv.push_str(&fields.join(","));
        csv.push_str("\r\n");
    }
    Ok((
        [
            ("content-type", "text/csv; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=financial-activity.csv",
            ),
            ("cache-control", "private, no-store"),
        ],
        csv,
    )
        .into_response())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .merge(aging::routes())
        .merge(profit::routes())
        .route("/api/admin/commerce/financial-activity", get(report))
        .route("/api/admin/commerce/financial-activity.csv", get(export))
}

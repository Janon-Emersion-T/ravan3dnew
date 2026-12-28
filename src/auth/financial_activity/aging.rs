use super::*;

#[derive(Deserialize)]
struct AgingFilters {
    side: Option<String>,
    customer: Option<Uuid>,
    partner: Option<Uuid>,
    first: Option<i32>,
    second: Option<i32>,
    third: Option<i32>,
    disputed: Option<bool>,
    #[serde(default)]
    page: u32,
}

async fn read(db: &PgPool, filter: &AgingFilters, limit: i64, offset: i64) -> Result<Value> {
    let first = filter.first.unwrap_or(30);
    let second = filter.second.unwrap_or(60);
    let third = filter.third.unwrap_or(90);
    if first < 1
        || first >= second
        || second >= third
        || third > 3650
        || filter.page > 10000
        || filter
            .side
            .as_deref()
            .is_some_and(|side| !matches!(side, "customer" | "partner"))
    {
        return Err(bad());
    }
    Ok(sqlx::query_scalar(include_str!("aging.sql"))
        .bind(&filter.side)
        .bind(filter.customer)
        .bind(filter.partner)
        .bind(limit)
        .bind(offset)
        .bind(first)
        .bind(second)
        .bind(third)
        .bind(filter.disputed)
        .fetch_one(db)
        .await?)
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<AgingFilters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    let mut data = read(
        &db,
        &filter,
        PAGE_SIZE + 1,
        i64::from(filter.page) * PAGE_SIZE,
    )
    .await?;
    let rows = data["entries"].as_array_mut().ok_or_else(bad)?;
    let more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    data["more"] = json!(more);
    Ok(delivery::private(data))
}

async fn export(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<AgingFilters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    let data = read(&db, &filter, EXPORT_LIMIT as i64 + 1, 0).await?;
    let rows = data["entries"].as_array().ok_or_else(bad)?;
    if rows.len() > EXPORT_LIMIT {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a narrower aging export",
        ));
    }
    let mut csv = String::from(
        "side,reference,customer_id,partner_id,due_on,due_basis,days_overdue,bucket,record_id,order_id,original_cents,payments_cents,credits_cents,applied_cents,disputed,overdue_cents,amount_cents,currency\r\n",
    );
    for row in rows {
        let fields = [
            "side",
            "reference",
            "customer_id",
            "partner_id",
            "due_on",
            "due_basis",
            "days_overdue",
            "bucket",
            "record_id",
            "order_id",
            "original_cents",
            "payments_cents",
            "credits_cents",
            "applied_cents",
            "disputed",
            "overdue_cents",
            "amount_cents",
        ];
        let cells: Vec<_> = fields
            .iter()
            .map(|key| {
                let value = &row[*key];
                if let Some(flag) = value.as_bool() {
                    return flag.to_string();
                }
                value.as_i64().map_or_else(
                    || csv_field(value.as_str().unwrap_or_default()),
                    |number| number.to_string(),
                )
            })
            .collect();
        csv.push_str(&cells.join(","));
        csv.push_str(",CAD\r\n");
    }
    Ok((
        [
            ("content-type", "text/csv; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=payment-aging.csv",
            ),
            ("cache-control", "private, no-store"),
        ],
        csv,
    )
        .into_response())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/commerce/financial-activity/aging", get(list))
        .route(
            "/api/admin/commerce/financial-activity/aging.csv",
            get(export),
        )
}

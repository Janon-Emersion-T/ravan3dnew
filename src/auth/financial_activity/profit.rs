use super::*;

#[derive(Deserialize)]
struct ProfitFilters {
    start: NaiveDate,
    end: NaiveDate,
    customer: Option<Uuid>,
    group: String,
    dimension: Option<String>,
    #[serde(default)]
    page: u32,
}

async fn read(db: &PgPool, filter: &ProfitFilters, limit: i64, offset: i64) -> Result<Value> {
    if filter.start > filter.end
        || filter.end > Utc::now().date_naive()
        || (filter.end - filter.start).num_days() > 365
        || filter.page > 10000
        || !matches!(
            filter.group.as_str(),
            "product" | "variant" | "customer" | "service" | "order"
        )
        || filter.dimension.as_ref().is_some_and(|v| v.len() > 64)
    {
        return Err(bad());
    }
    Ok(sqlx::query_scalar(include_str!("profit.sql"))
        .bind(filter.start)
        .bind(filter.end)
        .bind(filter.customer)
        .bind(&filter.group)
        .bind(&filter.dimension)
        .bind(limit)
        .bind(offset)
        .fetch_one(db)
        .await?)
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<ProfitFilters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    let mut data = read(
        &db,
        &filter,
        PAGE_SIZE + 1,
        i64::from(filter.page) * PAGE_SIZE,
    )
    .await?;
    let entries = data["entries"].as_array_mut().ok_or_else(bad)?;
    let more = entries.len() > PAGE_SIZE as usize;
    entries.truncate(PAGE_SIZE as usize);
    data["more"] = json!(more);
    Ok(delivery::private(data))
}

async fn export(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<ProfitFilters>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    let data = read(&db, &filter, EXPORT_LIMIT as i64 + 1, 0).await?;
    let rows = data["entries"].as_array().ok_or_else(bad)?;
    if rows.len() > EXPORT_LIMIT {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a narrower profitability export",
        ));
    }
    let fields = [
        "dimension",
        "orders",
        "lines",
        "incomplete",
        "missing_estimates",
        "revenue_cents",
        "estimated_cents",
        "actual_cents",
        "variance_cents",
        "estimated_margin_bps",
        "actual_margin_bps",
        "manufacturing_estimate_cents",
        "manufacturing_actual_cents",
        "manufacturing_variance_cents",
        "allocated_ai_cents",
    ];
    let mut csv = format!("group,{}\r\n", fields.join(","));
    for row in rows {
        let cells: Vec<_> = fields
            .iter()
            .map(|key| {
                let v = &row[*key];
                v.as_i64().map_or_else(
                    || csv_field(v.as_str().unwrap_or_default()),
                    |n| n.to_string(),
                )
            })
            .collect();
        csv.push_str(&format!("{},{}\r\n", filter.group, cells.join(",")));
    }
    Ok((
        [
            ("content-type", "text/csv; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=profitability.csv",
            ),
            ("cache-control", "private, no-store"),
        ],
        csv,
    )
        .into_response())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/financial-activity/profitability",
            get(list),
        )
        .route(
            "/api/admin/commerce/financial-activity/profitability.csv",
            get(export),
        )
}

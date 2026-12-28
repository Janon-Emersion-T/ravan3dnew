use super::*;
use axum::extract::Query;
use chrono::{NaiveDate, Utc};
use serde_json::Value;

#[derive(Deserialize)]
struct Design {
    request: Uuid,
    reference: String,
    amount: String,
    currency: String,
}

#[derive(Deserialize)]
struct Exchange {
    rate: String,
    source: String,
    effective_on: NaiveDate,
}

#[derive(Deserialize)]
struct Posting {
    id: Uuid,
    previous: Option<Uuid>,
    usage_id: Option<Uuid>,
    design: Option<Design>,
    exchange: Option<Exchange>,
    lines: Vec<Uuid>,
    note: String,
}

fn decimal(value: &str, scale: usize) -> bool {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    !whole.is_empty()
        && whole.len() <= 12
        && fraction.len() <= scale
        && !value.ends_with('.')
        && whole
            .bytes()
            .chain(fraction.bytes())
            .all(|c| c.is_ascii_digit())
        && value.bytes().any(|c| c.is_ascii_digit() && c != b'0')
}

async fn post_expense(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Posting>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, order_expenses::PERMISSION).await?;
    let note = order_expenses::text(&input.note, 1000)?;
    if input.lines.len() > 500
        || [
            input.previous.is_some(),
            input.usage_id.is_some(),
            input.design.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count()
            != 1
    {
        return Err(bad());
    }
    let (request, reference, amount, currency) = if let Some(d) = &input.design {
        if !decimal(&d.amount, 6)
            || d.currency.len() != 3
            || !d.currency.bytes().all(|v| v.is_ascii_uppercase())
        {
            return Err(bad());
        }
        (
            Some(d.request),
            Some(order_expenses::text(&d.reference, 140)?),
            Some(&d.amount),
            Some(&d.currency),
        )
    } else {
        (None, None, None, None)
    };
    let (rate, source, date) = if let Some(x) = &input.exchange {
        if !decimal(&x.rate, 12) || x.effective_on > Utc::now().date_naive() {
            return Err(bad());
        }
        (
            Some(&x.rate),
            Some(order_expenses::text(&x.source, 140)?),
            Some(x.effective_on),
        )
    } else {
        (None, None, None)
    };
    let mut tx = db.begin().await?;
    let inserted = sqlx::query(include_str!("shared_expenses.sql"))
        .bind(input.id)
        .bind(input.previous)
        .bind(input.usage_id)
        .bind(request)
        .bind(reference)
        .bind(amount)
        .bind(currency)
        .bind(rate)
        .bind(source)
        .bind(date)
        .bind(&input.lines)
        .bind(note)
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(order_expenses::expense_error)?;
    if inserted.rows_affected() == 0 {
        let replay:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM commerce_shared_expenses e
            WHERE id=$1 AND previous IS NOT DISTINCT FROM $2 AND ($2::uuid IS NOT NULL OR
                (usage_id IS NOT DISTINCT FROM $3 AND ($3::uuid IS NOT NULL OR
                 (reference=$4 AND original_amount=$5 AND currency=$6 AND project_id=(SELECT project_id FROM studio_service_requests WHERE id=$7)))))
              AND rate IS NOT DISTINCT FROM $8::text::numeric AND rate_source IS NOT DISTINCT FROM $9
              AND rate_on IS NOT DISTINCT FROM $10 AND note=$11 AND actor=$12
              AND ARRAY(SELECT a.line_id FROM jsonb_to_recordset(e.allocations) a(line_id uuid) ORDER BY a.line_id)
                = ARRAY(SELECT unnest($13::uuid[]) ORDER BY 1))")
            .bind(input.id).bind(input.previous).bind(input.usage_id).bind(reference).bind(amount)
            .bind(currency).bind(request).bind(rate).bind(source).bind(date).bind(note).bind(actor)
            .bind(&input.lines).fetch_one(&mut *tx).await?;
        return if replay {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(Error(
                StatusCode::CONFLICT,
                "Check the source, exchange rate, eligible lines and latest revision",
            ))
        };
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.shared_expense.recorded',jsonb_build_object('expense',$2::uuid,'previous',$3::uuid))")
        .bind(actor).bind(input.id).bind(input.previous).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Filter {
    project: Uuid,
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(filter): Query<Filter>,
) -> Result<Response> {
    staff::permission(&db, &h, "commerce.finance.report").await?;
    let data:Value=sqlx::query_scalar("SELECT jsonb_build_object(
        'usage',(SELECT coalesce(jsonb_agg(to_jsonb(u) ORDER BY created_at DESC),'[]') FROM (
            SELECT id,provider,operation,status,provider_cost,provider_currency,created_at
            FROM studio_usage WHERE project_id=$1 AND (status<>'released' OR provider_cost IS NOT NULL)) u),
        'design_requests',(SELECT coalesce(jsonb_agg(id),'[]') FROM studio_service_requests WHERE project_id=$1 AND kind='professional'),
        'lines',(SELECT coalesce(jsonb_agg(to_jsonb(l) ORDER BY order_id,line_id),'[]') FROM (
            SELECT line_id,order_id,origin,weight FROM commerce_project_lines l
            JOIN commerce_orders o ON o.id=l.order_id JOIN studio_projects p ON p.id=l.project_id AND p.user_id=l.user_id
            WHERE l.project_id=$1 AND o.status IN ('paid','fulfilled')) l),
        'history',(SELECT coalesce(jsonb_agg(to_jsonb(e) ORDER BY recorded_at DESC),'[]') FROM
            commerce_shared_expenses e WHERE project_id=$1))")
        .bind(filter.project).fetch_one(&db).await?;
    Ok(delivery::private(data))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/admin/commerce/shared-expenses",
        get(list).post(post_expense),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_rates() {
        for invalid in [
            "1e2",
            "-1",
            "0.0",
            "1.",
            "1.0000000000001",
            "NaN",
            ".1",
            " 1",
        ] {
            assert!(!decimal(invalid, 12));
        }
        assert!(decimal("0.000000000001", 12));
    }
}

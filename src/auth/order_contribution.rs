use super::*;
use axum::extract::Path;
use serde::Serialize;
use sqlx::FromRow;

const MISSING: Error = Error(StatusCode::NOT_FOUND, "Order unavailable");
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "Cost evidence does not support this review",
);

#[derive(FromRow, Serialize)]
struct Cost {
    kind: String,
    observed_cents: Option<i64>,
    #[serde(skip)]
    source_ids: Vec<Uuid>,
    unresolved_source: bool,
    review_state: Option<String>,
    #[serde(skip)]
    reviewed_cents: Option<i64>,
    #[serde(skip)]
    reviewed_ids: Option<Vec<Uuid>>,
}

impl Cost {
    fn supports(&self, state: &str) -> bool {
        match state {
            "unknown" => true,
            "confirmed_zero" | "not_applicable" => {
                !self.unresolved_source && self.source_ids.is_empty()
            }
            "complete" => !self.unresolved_source && self.observed_cents.is_some(),
            _ => false,
        }
    }

    fn confirmed(&self) -> Option<i64> {
        let state = self.review_state.as_deref()?;
        if !self.supports(state) || self.reviewed_ids.as_ref() != Some(&self.source_ids) {
            return None;
        }
        match state {
            "complete" if self.reviewed_cents == self.observed_cents => self.observed_cents,
            "confirmed_zero" | "not_applicable" => Some(0),
            _ => None,
        }
    }
}

#[derive(FromRow)]
struct Sale {
    status: String,
    total_cents: i64,
    tax_cents: i64,
    refunded_cents: i64,
    known_refund_tax_cents: i64,
    unknown_tax_count: i64,
    quote_estimate: Option<serde_json::Value>,
}

fn net_revenue(sale: &Sale) -> Option<i64> {
    if !matches!(sale.status.as_str(), "paid" | "fulfilled")
        || sale.refunded_cents > sale.total_cents
    {
        return None;
    }
    if sale.refunded_cents == sale.total_cents {
        return Some(0);
    }
    let tax = sale.known_refund_tax_cents;
    if sale.unknown_tax_count > 0 || !(0..=sale.tax_cents.min(sale.refunded_cents)).contains(&tax) {
        return None;
    }
    let net = sale.total_cents - sale.tax_cents - sale.refunded_cents + tax;
    (net >= 0).then_some(net)
}

fn margin(contribution: i128, revenue: i64) -> Option<String> {
    (revenue > 0).then(|| (contribution * 10000 / i128::from(revenue)).to_string())
}

async fn report(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, "commerce.finance.report").await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let sale: Sale = sqlx::query_as(
        "SELECT o.status,o.total_cents,o.tax_cents,
            coalesce(sum(r.amount_cents),0)::bigint AS refunded_cents,
            coalesce(sum(r.tax_cents),0)::bigint AS known_refund_tax_cents,
            count(r.refund_id) FILTER (WHERE r.tax_cents IS NULL) AS unknown_tax_count,
            p.snapshot->'amounts' AS quote_estimate
        FROM commerce_orders o LEFT JOIN commerce_order_refund_tax r ON r.order_id=o.id
        LEFT JOIN studio_manufacturing_prices p ON p.quote_id=o.studio_quote_id
        WHERE o.id=$1 GROUP BY o.id,p.snapshot",
    )
    .bind(order)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let costs: Vec<Cost> = sqlx::query_as("SELECT * FROM commerce_cost_evidence($1)")
        .bind(order)
        .fetch_all(&mut *tx)
        .await?;
    let allocations:serde_json::Value=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY line_id,kind),'[]') FROM (
        SELECT line_id,kind,sum(cents)::bigint AS allocated_cents FROM commerce_order_expense_allocations WHERE order_id=$1 GROUP BY line_id,kind) t")
        .bind(order).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let categories: Vec<_> = costs
        .iter()
        .map(|cost| json!({"cost":cost,"confirmed_cents":cost.confirmed()}))
        .collect();
    let reviewed_costs = costs.iter().try_fold(0_i128, |sum, cost| {
        cost.confirmed().map(|cents| sum + i128::from(cents))
    });
    let revenue = net_revenue(&sale);
    let contribution = revenue
        .zip(reviewed_costs)
        .map(|(revenue, cost)| i128::from(revenue) - cost);
    let actual_margin = contribution
        .zip(revenue)
        .and_then(|(value, revenue)| margin(value, revenue));
    let quote_estimate=sale.quote_estimate.and_then(|value| {
        let cents=value["estimated_contribution_cents"].as_i64()?;
        let price=value["amount_cents"].as_i64()?;
        Some(json!({"quoted_price_cents":price,"contribution_cents":cents,"margin_basis_points":margin(i128::from(cents),price)}))
    });
    Ok(delivery::private(
        json!({"net_revenue_cents":revenue,"refund_tax_pending":sale.unknown_tax_count>0 && sale.refunded_cents!=sale.total_cents,
        "categories":categories,"allocations":allocations,"actual_contribution_cents":contribution.map(|c|c.to_string()),
        "actual_margin_basis_points":actual_margin,"quote_estimate":quote_estimate}),
    ))
}

#[derive(Deserialize)]
struct Review {
    id: Uuid,
    state: String,
    note: String,
}

async fn review(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, kind)): Path<(Uuid, String)>,
    Json(input): Json<Review>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, order_expenses::PERMISSION).await?;
    let note = order_expenses::text(&input.note, 1000)?;
    let mut tx = db.begin().await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM commerce_orders WHERE id=$1 FOR NO KEY UPDATE")
        .bind(order)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(MISSING)?;
    let prior:Option<bool>=sqlx::query_scalar("SELECT order_id=$2 AND kind=$3 AND state=$4 AND note=$5 FROM commerce_order_cost_reviews WHERE id=$1")
        .bind(input.id).bind(order).bind(&kind).bind(&input.state).bind(note).fetch_optional(&mut *tx).await?;
    if let Some(matches) = prior {
        return if matches {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    let cost = sqlx::query_as::<_, Cost>("SELECT * FROM commerce_cost_evidence($1)")
        .bind(order)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .find(|cost| cost.kind == kind)
        .ok_or_else(bad)?;
    if !cost.supports(&input.state) {
        return Err(CONFLICT);
    }
    let cents = cost.observed_cents.filter(|_| input.state == "complete");
    let inserted=sqlx::query("INSERT INTO commerce_order_cost_reviews(id,order_id,kind,state,observed_cents,source_ids,note,actor)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(id) DO NOTHING")
        .bind(input.id).bind(order).bind(kind).bind(input.state).bind(cents).bind(cost.source_ids).bind(note).bind(actor)
        .execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/orders/{order}/contribution",
            get(report),
        )
        .route(
            "/api/admin/commerce/orders/{order}/cost-reviews/{kind}",
            post(review),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contribution_uses_refunded_tax_and_rejects_unattributed_partial_refunds() {
        let mut sale = Sale {
            status: "paid".into(),
            total_cents: 1130,
            tax_cents: 130,
            refunded_cents: 113,
            known_refund_tax_cents: 13,
            unknown_tax_count: 0,
            quote_estimate: None,
        };
        assert_eq!(net_revenue(&sale), Some(900));
        assert_eq!(margin(-90, 900).as_deref(), Some("-1000"));
        sale.unknown_tax_count = 1;
        assert_eq!(net_revenue(&sale), None);
        sale.refunded_cents = 1130;
        assert_eq!(net_revenue(&sale), Some(0));
        assert_eq!(margin(-90, 0), None);
    }
}

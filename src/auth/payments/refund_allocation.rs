use super::*;
use serde::Serialize;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Selection {
    Line { line_id: Uuid, quantity: i32 },
    Shipping,
}

const INVALID: Error = Error(
    StatusCode::CONFLICT,
    "The selected units or shipping charge are unavailable for an allocated refund",
);

pub(super) async fn price(
    tx: &mut Transaction<'_, Postgres>,
    order: Uuid,
    recorded: &Order,
    selection: Option<&Selection>,
) -> Result<Option<(i64, i64)>> {
    let (has_generic, has_scoped, blocked): (bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM commerce_refunds WHERE order_id=$1 AND allocation IS NULL AND status NOT IN ('failed','canceled')),
                EXISTS(SELECT 1 FROM commerce_refunds WHERE order_id=$1 AND allocation IS NOT NULL AND status NOT IN ('failed','canceled')),
                EXISTS(SELECT 1 FROM commerce_refunds WHERE order_id=$1 AND allocation IS NOT NULL
                       AND status NOT IN ('failed','canceled','succeeded'))",
    )
    .bind(order)
    .fetch_one(&mut **tx)
    .await?;
    let Some(selection) = selection else {
        if has_scoped {
            return Err(INVALID);
        }
        return Ok(None);
    };
    if has_generic || blocked {
        return Err(INVALID);
    }
    let result = match *selection {
        Selection::Shipping => {
            let (tax, already): (Option<i64>,bool)=sqlx::query_as(
                "SELECT (checkout_tax_evidence->>'shipping_tax_cents')::bigint,
                        EXISTS(SELECT 1 FROM commerce_refunds WHERE order_id=$1
                               AND allocation->>'kind'='shipping' AND status NOT IN ('failed','canceled'))
                 FROM commerce_orders WHERE id=$1",
            ).bind(order).fetch_one(&mut **tx).await?;
            if already || recorded.shipping_cents == 0 {
                return Err(INVALID);
            }
            let tax = tax_evidence(recorded, tax)?;
            (recorded.shipping_cents + tax, tax)
        }
        Selection::Line { line_id, quantity } => {
            let (unit, count, tax, used): (i64,i32,Option<i64>,i64)=sqlx::query_as(
                "SELECT l.unit_cents,l.quantity,
                    CASE WHEN l.checkout_tax_evidence IS NOT NULL THEN
                        (SELECT coalesce(sum((c->>'amount_cents')::bigint),0)::bigint
                         FROM jsonb_array_elements(l.checkout_tax_evidence) c) END,
                    (SELECT coalesce(sum((allocation->>'quantity')::bigint),0)::bigint
                     FROM commerce_refunds WHERE order_id=$1 AND allocation->>'line_id'=$2::uuid::text
                       AND status NOT IN ('failed','canceled'))
                 FROM commerce_order_lines l WHERE l.order_id=$1 AND l.id=$2
                   AND l.origin IN ('catalog_product','catalog_variant','catalog_customized','studio_model')",
            ).bind(order).bind(line_id).fetch_optional(&mut **tx).await?.ok_or(INVALID)?;
            let next = used + i64::from(quantity);
            if quantity <= 0 || next > i64::from(count) {
                return Err(INVALID);
            }
            let tax = tax_evidence(recorded, tax)?;
            let apportioned = |units: i64| i128::from(tax) * i128::from(units) / i128::from(count);
            let tax = i64::try_from(apportioned(next) - apportioned(used)).map_err(|_| INVALID)?;
            (unit * i64::from(quantity) + tax, tax)
        }
    };
    super::tax_ledger::require_scoped_sale(
        tx,
        order,
        matches!(selection, Selection::Shipping),
        result.0 - result.1,
        result.1,
    )
    .await?;
    Ok(Some(result))
}

fn tax_evidence(order: &Order, tax: Option<i64>) -> Result<i64> {
    if order.tax_cents == 0 {
        return Ok(0);
    }
    tax.filter(|amount| (0..=order.tax_cents).contains(amount))
        .ok_or(INVALID)
}

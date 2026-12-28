use super::*;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

const PRICING: &str = "manufacturing.pricing.manage";
const QUOTING: &str = "manufacturing.quotes.manage";
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize, Serialize, FromRow)]
struct Policy {
    #[serde(default)]
    revision: i64,
    method: String,
    rate_basis_points: i32,
    payment_basis_points: i32,
    payment_fixed_cents: i32,
    packaging_cents: i32,
    overhead_cents: i32,
    minimum_cents: i32,
    membership_discount: bool,
}

impl Policy {
    fn validate(&self) -> Result<()> {
        if !matches!(self.method.as_str(), "markup" | "margin")
            || !(0..=9000).contains(&self.rate_basis_points)
            || !(0..=2000).contains(&self.payment_basis_points)
            || (self.method == "margin"
                && self.rate_basis_points + self.payment_basis_points > 9500)
            || !(0..=100000).contains(&self.payment_fixed_cents)
            || [self.packaging_cents, self.overhead_cents]
                .iter()
                .any(|c| !(0..=1000000).contains(c))
            || !(0..=100000000).contains(&self.minimum_cents)
        {
            return Err(bad());
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
pub(in crate::auth) struct Inputs {
    pub approval: Uuid,
    #[serde(default)]
    ai_cents: i32,
    #[serde(default)]
    design_cents: i32,
    #[serde(default)]
    customization_cents: i32,
    #[serde(default)]
    extra_cents: i32,
    #[serde(default)]
    pub expected_cents: Option<i64>,
}

#[derive(Serialize)]
struct Amounts {
    undiscounted_cents: i64,
    discount_cents: i64,
    amount_cents: i64,
    estimated_fee_cents: i64,
    estimated_contribution_cents: i64,
}

#[derive(FromRow)]
struct Approval {
    version: Uuid,
    committed_cents: i64,
    quantity: i32,
    expires_at: DateTime<Utc>,
    customer: Uuid,
    snapshot: String,
}

pub(in crate::auth) struct Price {
    pub amount: i64,
    pub version: Uuid,
    pub quantity: i32,
    pub expires_at: DateTime<Utc>,
    snapshot: Value,
}

fn div_up(n: i64, d: i64) -> i64 {
    (n + d - 1) / d
}

fn discount_floor(policy: &Policy, direct_cents: i64) -> i64 {
    div_up(
        (direct_cents + i64::from(policy.payment_fixed_cents)) * 10000,
        10000 - i64::from(policy.payment_basis_points),
    )
    .max(i64::from(policy.minimum_cents))
}

pub(in crate::auth) fn promotion_price(
    snapshot: &str,
    subtotal: i64,
) -> Result<promotions::ServicePrice> {
    let snapshot: Value = delivery::decode(snapshot)?;
    let policy: Policy = serde_json::from_value(snapshot["policy"].clone()).map_err(|_| bad())?;
    policy.validate()?;
    let direct = snapshot["direct_cost_cents"]
        .as_i64()
        .filter(|cost| (0..=100_000_000).contains(cost))
        .ok_or_else(bad)?;
    let floor = discount_floor(&policy, direct);
    if floor > subtotal || snapshot["amounts"]["amount_cents"].as_i64() != Some(subtotal) {
        return Err(bad());
    }
    Ok(promotions::ServicePrice {
        subtotal,
        floor,
        membership_discount: snapshot["amounts"]["discount_cents"]
            .as_i64()
            .is_some_and(|n| n > 0),
    })
}

fn amounts(policy: &Policy, direct: i64, membership_bps: i32) -> Result<Amounts> {
    policy.validate()?;
    if !(0..=100000000).contains(&direct) || !(0..=5000).contains(&membership_bps) {
        return Err(bad());
    }
    let bp = 10000_i64;
    let pct = i64::from(policy.payment_basis_points);
    let rate = i64::from(policy.rate_basis_points);
    let fixed = i64::from(policy.payment_fixed_cents);
    let basis = direct + fixed;
    let margin = policy.method == "margin";
    let fee = |price| fixed + div_up(price * pct, bp);
    let target = |price| {
        if margin {
            div_up(price * rate, bp)
        } else {
            div_up(basis * rate, bp)
        }
    };
    let floor = discount_floor(policy, direct);
    let mut undiscounted = if margin {
        div_up(basis * bp, bp - pct - rate)
    } else {
        div_up((basis + target(0)) * bp, bp - pct)
    };
    undiscounted = undiscounted.max(floor);
    while undiscounted - fee(undiscounted) - direct < target(undiscounted) {
        undiscounted += 1;
    }
    if undiscounted > 100000000 {
        return Err(Error(
            StatusCode::CONFLICT,
            "The calculated retail quotation exceeds the price limit",
        ));
    }
    let discount = if policy.membership_discount {
        ((undiscounted * i64::from(membership_bps) + 5000) / bp).min(undiscounted - floor)
    } else {
        0
    };
    let amount = undiscounted - discount;
    Ok(Amounts {
        undiscounted_cents: undiscounted,
        discount_cents: discount,
        amount_cents: amount,
        estimated_fee_cents: fee(amount),
        estimated_contribution_cents: amount - fee(amount) - direct,
    })
}

pub(in crate::auth) fn retail_price(
    settings: Value,
    base: i64,
    override_cents: Option<i64>,
) -> Result<(i64, i64, bool)> {
    let policy: Policy = serde_json::from_value(settings).map_err(|_| bad())?;
    let direct = base
        .checked_add(i64::from(policy.overhead_cents) + i64::from(policy.packaging_cents))
        .ok_or_else(bad)?;
    let calculated = amounts(&policy, direct, 0)?;
    let floor = discount_floor(&policy, direct);
    let retail = override_cents.unwrap_or(calculated.amount_cents);
    if !(floor..=100_000_000).contains(&retail) {
        return Err(bad());
    }
    Ok((retail, floor, policy.membership_discount))
}

async fn policy(tx: &mut Tx<'_>) -> Result<Policy> {
    Ok(
        sqlx::query_as("SELECT * FROM manufacturing_retail_policy FOR SHARE")
            .fetch_one(&mut **tx)
            .await?,
    )
}

pub(in crate::auth) async fn price(
    tx: &mut Tx<'_>,
    service: Uuid,
    input: &Inputs,
) -> Result<Price> {
    if [
        input.ai_cents,
        input.design_cents,
        input.customization_cents,
        input.extra_cents,
    ]
    .iter()
    .any(|c| !(0..=10000000).contains(c))
    {
        return Err(bad());
    }
    let approved:Approval=sqlx::query_as("SELECT r.version_id AS version,a.total_cents AS committed_cents,
        (r.specification->>'quantity')::integer AS quantity,q.expires_at,p.user_id AS customer,a.snapshot::text
        FROM manufacturing_approved_quotes a JOIN manufacturing_quote_requests r ON r.id=a.request_id
        JOIN manufacturing_quote_responses q ON q.id=a.response_id JOIN studio_service_requests s ON s.id=r.service_id
        JOIN studio_projects p ON p.id=s.project_id
        WHERE a.request_id=$1 AND r.service_id=$2 AND s.kind='manufacturing' AND s.state IN ('requested','assigned','changes','quoted')
        AND p.state<>'deleted' AND q.expires_at>now()
        AND (SELECT decision FROM studio_reviews WHERE version_id=r.version_id ORDER BY id DESC LIMIT 1)='approved'")
        .bind(input.approval).bind(service).fetch_optional(&mut **tx).await?.ok_or(MISSING)?;
    let policy = policy(tx).await?;
    let discount: i32 = sqlx::query_scalar(
        "SELECT coalesce((SELECT discount_basis_points FROM effective_membership($1)),0)",
    )
    .bind(approved.customer)
    .fetch_one(&mut **tx)
    .await?;
    let direct = approved.committed_cents
        + [
            policy.packaging_cents,
            policy.overhead_cents,
            input.ai_cents,
            input.design_cents,
            input.customization_cents,
            input.extra_cents,
        ]
        .into_iter()
        .map(i64::from)
        .sum::<i64>();
    let amounts = amounts(&policy, direct, discount)?;
    let snapshot = json!({"currency":"CAD","approval":input.approval,"partner_quote":delivery::decode(&approved.snapshot)?,
        "policy":policy,"additional_costs":{"ai_cents":input.ai_cents,"design_cents":input.design_cents,
            "customization_cents":input.customization_cents,"other_cents":input.extra_cents},
        "membership_rate_basis_points":discount,"direct_cost_cents":direct,"amounts":amounts});
    Ok(Price {
        amount: amounts.amount_cents,
        version: approved.version,
        quantity: approved.quantity,
        expires_at: approved.expires_at,
        snapshot,
    })
}

pub(in crate::auth) async fn freeze(
    tx: &mut Tx<'_>,
    id: Uuid,
    approval: Uuid,
    price: &Price,
) -> Result<()> {
    sqlx::query("INSERT INTO studio_manufacturing_prices(quote_id,approval_id,snapshot) VALUES($1,$2,$3::jsonb)")
        .bind(id).bind(approval).bind(price.snapshot.to_string()).execute(&mut **tx).await?;
    Ok(())
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(service): Path<Uuid>,
    Json(input): Json<Inputs>,
) -> Result<Response> {
    origin(&h)?;
    staff::permission(&db, &h, QUOTING).await?;
    staff::permission(&db, &h, "studio.review").await?;
    let mut tx = db.begin().await?;
    let price = price(&mut tx, service, &input).await?;
    Ok(delivery::private(
        json!({"amount_cents":price.amount,"quantity":price.quantity,"version":price.version,
        "expires_at":price.expires_at,"calculation":price.snapshot["amounts"]}),
    ))
}

async fn read(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, PRICING).await?;
    let mut tx = db.begin().await?;
    Ok(delivery::private(json!(policy(&mut tx).await?)))
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Policy>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, PRICING).await?;
    input.validate()?;
    let mut tx = db.begin().await?;
    let changed=sqlx::query("UPDATE manufacturing_retail_policy SET revision=revision+1,method=$1,rate_basis_points=$2,
        payment_basis_points=$3,payment_fixed_cents=$4,packaging_cents=$5,overhead_cents=$6,minimum_cents=$7,
        membership_discount=$8 WHERE revision=$9")
        .bind(&input.method).bind(input.rate_basis_points).bind(input.payment_basis_points)
        .bind(input.payment_fixed_cents).bind(input.packaging_cents).bind(input.overhead_cents)
        .bind(input.minimum_cents).bind(input.membership_discount).bind(input.revision).execute(&mut *tx).await?;
    if changed.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Reload the updated pricing policy",
        ));
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.retail_policy',$2::jsonb)")
        .bind(actor).bind(json!(input).to_string()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/retail-policy",
            get(read).post(save),
        )
        .route(
            "/api/admin/manufacturing/services/{service}/retail-preview",
            post(preview),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_retail_floors_include_fees_and_distinguish_margin_from_markup() {
        let mut policy = Policy {
            revision: 1,
            method: "markup".into(),
            rate_basis_points: 2000,
            payment_basis_points: 290,
            payment_fixed_cents: 30,
            packaging_cents: 0,
            overhead_cents: 0,
            minimum_cents: 0,
            membership_discount: false,
        };
        let markup = amounts(&policy, 10000, 0).unwrap();
        assert_eq!(markup.amount_cents, 12396);
        assert_eq!(markup.estimated_contribution_cents, 2006);
        policy.method = "margin".into();
        let margin = amounts(&policy, 10000, 0).unwrap();
        assert_eq!(margin.amount_cents, 13010);
        assert!(margin.estimated_contribution_cents >= div_up(margin.amount_cents * 2000, 10000));
        policy.membership_discount = true;
        let member = amounts(&policy, 10000, 5000).unwrap();
        assert_eq!(member.amount_cents, 10330);
        assert_eq!(member.estimated_contribution_cents, 0);
        policy.minimum_cents = 14000;
        assert_eq!(amounts(&policy, 10000, 5000).unwrap().amount_cents, 14000);
    }
}

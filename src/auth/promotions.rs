use super::*;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, Postgres, Transaction};

const INVALID: Error = Error(
    StatusCode::CONFLICT,
    "This code is unavailable for the current checkout",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize, Serialize, FromRow)]
struct Rule {
    id: Uuid,
    code: String,
    enabled: bool,
    kind: String,
    amount: i32,
    customer_id: Option<Uuid>,
    tier_id: Option<Uuid>,
    product_id: Option<Uuid>,
    membership_stack: bool,
    starts_at: Option<DateTime<Utc>>,
    ends_at: Option<DateTime<Utc>>,
    max_uses: Option<i32>,
    max_per_customer: i32,
    #[serde(default = "catalog_scope")]
    scopes: Vec<String>,
    #[serde(default)]
    refund_restores_use: bool,
    #[serde(default)]
    stackable: bool,
    stacking_group: Option<String>,
    #[serde(default)]
    stack_priority: i32,
}

#[derive(FromRow)]
struct ActiveRule {
    id: Uuid,
    code: String,
    kind: String,
    amount: i32,
    actor: Uuid,
    membership_stack: bool,
    product_id: Option<Uuid>,
    max_uses: Option<i32>,
    max_per_customer: i32,
    refund_restores_use: bool,
    stackable: bool,
    stacking_group: Option<String>,
    stack_priority: i32,
}

#[derive(Clone, Serialize)]
pub(super) struct Applied {
    id: Uuid,
    pub(super) code: String,
    kind: String,
    configured_amount: i32,
    #[serde(skip)]
    actor: Uuid,
    pub(super) discount_cents: i64,
    pub(super) free_shipping: bool,
    pub(super) credits: i32,
    refund_restores_use: bool,
    line_discounts: Vec<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    entries: Vec<Applied>,
}

fn catalog_scope() -> Vec<String> {
    vec!["catalog".to_owned()]
}

#[derive(Clone, Copy)]
pub(super) enum Service {
    Credits,
    Digital,
    Design,
    Customized,
    Manufacturing,
    Generation,
    Regeneration,
    Membership,
    Processing,
}

impl Service {
    fn scope(self) -> &'static str {
        match self {
            Self::Credits => "credits",
            Self::Digital => "digital",
            Self::Design => "design",
            Self::Customized => "customized",
            Self::Manufacturing => "manufacturing",
            Self::Generation => "generation",
            Self::Regeneration => "regeneration",
            Self::Membership => "membership",
            Self::Processing => "processing",
        }
    }
}

#[derive(Deserialize)]
struct Code {
    code: Option<String>,
}

fn normalize(value: &str) -> Result<String> {
    let code = value.trim().to_ascii_uppercase();
    let bytes = code.as_bytes();
    if !(3..=32).contains(&bytes.len())
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    {
        return Err(bad());
    }
    Ok(code)
}

const MAX_CODES: usize = 5;

fn codes(input: Option<&str>) -> Result<Vec<String>> {
    let Some(input) = input.filter(|text| !text.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    if input.len() > 34 * MAX_CODES {
        return Err(bad());
    }
    let mut codes = input
        .split(',')
        .map(normalize)
        .collect::<Result<Vec<_>>>()?;
    if codes.len() > MAX_CODES {
        return Err(bad());
    }
    codes.sort_unstable();
    if codes.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(bad());
    }
    Ok(codes)
}

async fn selected(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let code: Option<String> = sqlx::query_scalar(
        "SELECT string_agg(p.code, ', ' ORDER BY p.stack_priority DESC,p.code)
         FROM cart_promotion_codes c JOIN promotion_codes p ON p.id=c.promotion_id WHERE c.user_id=$1",
    )
    .bind(user)
    .fetch_one(&db)
    .await?;
    Ok(delivery::private(json!({"code":code})))
}

async fn select(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(payload): Json<Code>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let requested = codes(payload.code.as_deref())?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let eligible: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM promotion_codes p WHERE code=ANY($1)
         AND 'catalog'=ANY(p.scopes) AND enabled AND (customer_id IS NULL OR customer_id=$2)
         AND (tier_id IS NULL OR EXISTS (SELECT 1 FROM effective_membership($2) m WHERE m.id=p.tier_id))
         AND (starts_at IS NULL OR starts_at<=now()) AND (ends_at IS NULL OR ends_at>now())",
    )
    .bind(&requested).bind(user).fetch_all(&mut *tx).await?;
    if eligible.len() != requested.len() {
        return Err(INVALID);
    }
    sqlx::query("DELETE FROM cart_promotion_codes WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO cart_promotion_codes(user_id,promotion_id)
         SELECT $1,id FROM unnest($2::uuid[]) AS eligible(id)",
    )
    .bind(user)
    .bind(&eligible)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_rules(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "promotions.manage").await?;
    let rows: Vec<Rule> = sqlx::query_as("SELECT * FROM promotion_codes ORDER BY code LIMIT 1000")
        .fetch_all(&db)
        .await?;
    Ok(delivery::private(json!(rows)))
}

async fn save_rule(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut input): Json<Rule>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "promotions.manage").await?;
    input.code = normalize(&input.code)?;
    input.stacking_group = input
        .stacking_group
        .as_deref()
        .filter(|group| !group.trim().is_empty())
        .map(normalize)
        .transpose()?;
    if (!input.stackable && input.stacking_group.is_some())
        || !(-1000..=1000).contains(&input.stack_priority)
    {
        return Err(bad());
    }
    input.scopes.sort_unstable();
    input.scopes.dedup();
    if input.scopes.is_empty()
        || input.scopes.iter().any(|scope| {
            !matches!(
                scope.as_str(),
                "catalog"
                    | "credits"
                    | "digital"
                    | "design"
                    | "customized"
                    | "manufacturing"
                    | "generation"
                    | "regeneration"
                    | "membership"
                    | "processing"
            )
        })
        || ((input.product_id.is_some() || input.kind == "free_shipping")
            && input.scopes != catalog_scope())
    {
        return Err(bad());
    }
    let generation_scopes = input
        .scopes
        .iter()
        .filter(|scope| matches!(scope.as_str(), "generation" | "regeneration" | "processing"))
        .count();
    if generation_scopes > 0
        && (generation_scopes != input.scopes.len()
            || !matches!(input.kind.as_str(), "fixed" | "percent")
            || (input.kind == "fixed" && input.amount > 100))
    {
        return Err(bad());
    }
    let valid_amount = match input.kind.as_str() {
        "percent" => (1..=10000).contains(&input.amount),
        "fixed" => (1..=10000000).contains(&input.amount),
        "credits" => (1..=1000).contains(&input.amount),
        "free_shipping" => input.amount == 0,
        _ => false,
    };
    if !valid_amount
        || !(1..=1000000).contains(&input.max_per_customer)
        || input.max_uses.is_some_and(|n| !(1..=1000000).contains(&n))
        || input
            .starts_at
            .zip(input.ends_at)
            .is_some_and(|(a, b)| a >= b)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let saved=sqlx::query("INSERT INTO promotion_codes(id,code,enabled,kind,amount,customer_id,tier_id,product_id,
        membership_stack,starts_at,ends_at,max_uses,max_per_customer,actor,scopes,refund_restores_use,
        stackable,stacking_group,stack_priority)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
        ON CONFLICT(id) DO UPDATE SET code=excluded.code,enabled=excluded.enabled,kind=excluded.kind,
          amount=excluded.amount,customer_id=excluded.customer_id,tier_id=excluded.tier_id,product_id=excluded.product_id,
          membership_stack=excluded.membership_stack,starts_at=excluded.starts_at,ends_at=excluded.ends_at,
          max_uses=excluded.max_uses,max_per_customer=excluded.max_per_customer,actor=excluded.actor,scopes=excluded.scopes,refund_restores_use=excluded.refund_restores_use,
          stackable=excluded.stackable,stacking_group=excluded.stacking_group,stack_priority=excluded.stack_priority")
        .bind(input.id).bind(&input.code).bind(input.enabled).bind(&input.kind).bind(input.amount)
        .bind(input.customer_id).bind(input.tier_id).bind(input.product_id).bind(input.membership_stack)
        .bind(input.starts_at).bind(input.ends_at).bind(input.max_uses).bind(input.max_per_customer)
        .bind(actor).bind(&input.scopes).bind(input.refund_restores_use)
        .bind(input.stackable).bind(&input.stacking_group).bind(input.stack_priority).execute(&mut *tx).await;
    if let Err(err) = saved {
        if err
            .as_database_error()
            .is_some_and(|db| db.is_unique_violation() || db.is_foreign_key_violation())
        {
            return Err(bad());
        }
        return Err(err.into());
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'commerce.promotion.save',$2::jsonb)")
        .bind(actor).bind(json!(input).to_string()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn review(
    tx: &mut Tx<'_>,
    user: Uuid,
    items: &[checkout::Offer],
    shipping: bool,
    reserve: bool,
) -> Result<Option<Applied>> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT promotion_id FROM cart_promotion_codes WHERE user_id=$1")
            .bind(user)
            .fetch_all(&mut **tx)
            .await?;
    let rules = active_rules(tx, user, &ids, "catalog", reserve).await?;
    let prices = items
        .iter()
        .map(|item| item.unit_cents.unwrap_or_default() * i64::from(item.quantity))
        .collect();
    apply_rules(
        rules,
        prices,
        items
            .iter()
            .map(|item| item.floor_cents * i64::from(item.quantity))
            .collect(),
        |rule, index| {
            rule.product_id
                .is_none_or(|id| id == items[index].product_id)
        },
        shipping,
    )
}

async fn active_rules(
    tx: &mut Tx<'_>,
    user: Uuid,
    ids: &[Uuid],
    scope: &str,
    reserve: bool,
) -> Result<Vec<ActiveRule>> {
    if ids.len() > MAX_CODES {
        return Err(INVALID);
    }
    if reserve && !ids.is_empty() {
        let locked: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM promotion_codes WHERE id=ANY($1) AND $2=ANY(scopes) ORDER BY id FOR UPDATE",
        )
        .bind(ids).bind(scope)
        .fetch_all(&mut **tx)
        .await?;
        if locked.len() != ids.len() {
            return Err(INVALID);
        }
    }
    let mut result = Vec::with_capacity(ids.len());
    for id in ids {
        result.push(active_rule(tx, user, *id, scope).await?);
    }
    result.sort_unstable_by(|first, second| {
        second
            .stack_priority
            .cmp(&first.stack_priority)
            .then_with(|| first.code.cmp(&second.code))
    });
    if result.len() > 1 {
        let mut groups = std::collections::HashSet::new();
        if result.iter().any(|rule| {
            !rule.stackable
                || rule
                    .stacking_group
                    .as_ref()
                    .is_some_and(|group| !groups.insert(group))
        }) {
            return Err(Error(
                StatusCode::CONFLICT,
                "The selected promotion codes cannot be combined",
            ));
        }
    }
    Ok(result)
}

async fn active_rule(tx: &mut Tx<'_>, user: Uuid, id: Uuid, scope: &str) -> Result<ActiveRule> {
    let row: ActiveRule = sqlx::query_as(
        "SELECT p.id,p.code,p.kind,p.amount,p.actor,p.membership_stack,p.product_id,p.max_uses,p.max_per_customer,p.refund_restores_use,p.stackable,p.stacking_group,p.stack_priority FROM promotion_codes p
         LEFT JOIN effective_membership($2) m ON true
         WHERE p.id=$1 AND p.enabled AND $3=ANY(p.scopes) AND (p.customer_id IS NULL OR p.customer_id=$2)
           AND (p.tier_id IS NULL OR p.tier_id=m.id)
           AND ($3<>'catalog' OR p.membership_stack OR coalesce(m.discount_basis_points,0)=0)
           AND (p.starts_at IS NULL OR p.starts_at<=now()) AND (p.ends_at IS NULL OR p.ends_at>now())")
        .bind(id).bind(user).bind(scope).fetch_optional(&mut **tx).await?.ok_or(INVALID)?;
    let (uses, mine): (i64, i64) = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE r.user_id=$2)
         FROM commerce_promotion_redemptions r
         LEFT JOIN commerce_orders o ON o.id=r.order_id
         LEFT JOIN studio_jobs j ON j.id=r.studio_job_id
         LEFT JOIN membership_subscriptions s ON s.id=r.membership_subscription_id
         LEFT JOIN membership_subscription_invoices invoice ON invoice.invoice_id=s.purchase_promotion_invoice
         WHERE r.promotion_id=$1 AND (
             j.credit_state<>'released'
             OR (s.id IS NOT NULL AND (
                 (invoice.invoice_id IS NULL AND s.ended_at IS NULL
                       AND (s.checkout_attempted OR s.checkout_expires_at>now()))
                 OR (invoice.invoice_id IS NOT NULL AND NOT (
                     coalesce((r.snapshot->>'refund_restores_use')::boolean,false)
                     AND invoice.paid_cents>0 AND invoice.refunded_cents=invoice.paid_cents
                     AND NOT EXISTS (SELECT 1 FROM studio_job_credit_allocations a JOIN studio_jobs job ON job.id=a.job_id
                                     WHERE a.grant_id=r.grant_id AND job.credit_state<>'released')
                 ))
             ))
             OR (o.status NOT IN ('cancelled','expired')
                 AND NOT (coalesce((r.snapshot->>'refund_restores_use')::boolean,false) AND o.total_cents>0
                   AND NOT EXISTS (SELECT 1 FROM studio_job_credit_allocations allocation
                     JOIN studio_jobs job ON job.id=allocation.job_id
                     WHERE allocation.grant_id=r.grant_id AND job.credit_state<>'released')
                   AND (SELECT coalesce(sum(f.amount_cents),0) FROM commerce_refunds f
                       WHERE f.order_id=o.id AND f.status='succeeded')>=o.total_cents))
         )",
    )
    .bind(id)
    .bind(user)
    .fetch_one(&mut **tx)
    .await?;
    if row.max_uses.is_some_and(|max| uses >= i64::from(max))
        || mine >= i64::from(row.max_per_customer)
    {
        return Err(INVALID);
    }
    Ok(row)
}

fn apply(rule: ActiveRule, eligible: impl IntoIterator<Item = i64>) -> Applied {
    let mut remaining = i64::from(rule.amount);
    let line_discounts: Vec<i64> = eligible
        .into_iter()
        .map(|cents| match rule.kind.as_str() {
            "percent" => ((i128::from(cents) * i128::from(rule.amount) + 5000) / 10000) as i64,
            "fixed" => {
                let value = remaining.min(cents);
                remaining -= value;
                value
            }
            _ => 0,
        })
        .collect();
    Applied {
        id: rule.id,
        code: rule.code,
        free_shipping: rule.kind == "free_shipping",
        credits: if rule.kind == "credits" {
            rule.amount
        } else {
            0
        },
        kind: rule.kind,
        configured_amount: rule.amount,
        actor: rule.actor,
        refund_restores_use: rule.refund_restores_use,
        discount_cents: line_discounts.iter().sum(),
        line_discounts,
        entries: Vec::new(),
    }
}

fn apply_rules(
    rules: Vec<ActiveRule>,
    mut remaining: Vec<i64>,
    floors: Vec<i64>,
    can_apply: impl Fn(&ActiveRule, usize) -> bool,
    shipping: bool,
) -> Result<Option<Applied>> {
    let stacked = rules.len() > 1;
    let mut entries = Vec::with_capacity(rules.len());
    let has_floor = floors.iter().any(|v| *v > 0);
    let mut free_shipping = false;
    for rule in rules {
        if (rule.kind == "free_shipping" && (!shipping || free_shipping))
            || !(0..remaining.len()).any(|index| can_apply(&rule, index))
        {
            return Err(INVALID);
        }
        let eligible: Vec<i64> = remaining
            .iter()
            .enumerate()
            .map(|(index, amount)| {
                if can_apply(&rule, index) {
                    let available = (*amount - floors[index]).max(0);
                    if rule.kind == "fixed" {
                        available
                    } else {
                        *amount
                    }
                } else {
                    0
                }
            })
            .collect();
        let mut applied = apply(rule, eligible);
        for (index, discount) in applied.line_discounts.iter_mut().enumerate() {
            *discount = (*discount).min((remaining[index] - floors[index]).max(0));
        }
        applied.discount_cents = applied.line_discounts.iter().sum();
        if (stacked || has_floor)
            && applied.discount_cents == 0
            && applied.credits == 0
            && !applied.free_shipping
        {
            return Err(INVALID);
        }
        free_shipping |= applied.free_shipping;
        for (amount, discount) in remaining.iter_mut().zip(&applied.line_discounts) {
            *amount -= *discount;
        }
        entries.push(applied);
    }
    if !stacked {
        return Ok(entries.pop());
    }
    let mut result = entries[0].clone();
    result.code = entries
        .iter()
        .map(|entry| entry.code.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    result.kind = "stack".into();
    result.discount_cents = entries.iter().map(|entry| entry.discount_cents).sum();
    result.credits = entries.iter().map(|entry| entry.credits).sum();
    result.free_shipping = free_shipping;
    result.line_discounts = (0..remaining.len())
        .map(|index| {
            entries
                .iter()
                .map(|entry| entry.line_discounts[index])
                .sum()
        })
        .collect();
    result.entries = entries;
    Ok(Some(result))
}

pub(super) async fn review_service(
    tx: &mut Tx<'_>,
    user: Uuid,
    service: Service,
    code: Option<&str>,
    subtotal: i64,
    reserve: bool,
) -> Result<Option<Applied>> {
    review_service_price(
        tx,
        user,
        service,
        code,
        ServicePrice {
            subtotal,
            floor: 0,
            membership_discount: false,
        },
        reserve,
    )
    .await
}

pub(super) struct ServicePrice {
    pub(super) subtotal: i64,
    pub(super) floor: i64,
    pub(super) membership_discount: bool,
}

pub(super) async fn review_service_price(
    tx: &mut Tx<'_>,
    user: Uuid,
    service: Service,
    code: Option<&str>,
    price: ServicePrice,
    reserve: bool,
) -> Result<Option<Applied>> {
    let requested = codes(code)?;
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM promotion_codes WHERE code=ANY($1)")
        .bind(&requested)
        .fetch_all(&mut **tx)
        .await?;
    if ids.len() != requested.len() {
        return Err(INVALID);
    }
    let rules = active_rules(tx, user, &ids, service.scope(), reserve).await?;
    if rules.iter().any(|rule| {
        rule.product_id.is_some() || (price.membership_discount && !rule.membership_stack)
    }) {
        return Err(INVALID);
    }
    apply_rules(
        rules,
        vec![price.subtotal],
        vec![price.floor],
        |_, _| true,
        false,
    )
}

pub(super) fn version(applied: Option<&Applied>) -> Result<Option<String>> {
    applied
        .map(|value| {
            let snapshot = serde_json::to_string(value).map_err(|_| bad())?;
            Ok(digest(&snapshot)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect())
        })
        .transpose()
}

pub(super) async fn record_redemption(
    tx: &mut Tx<'_>,
    user: Uuid,
    order: Uuid,
    applied: Option<&Applied>,
) -> Result<()> {
    record_application(tx, user, Some(order), None, None, applied).await
}

pub(super) async fn record_generation(
    tx: &mut Tx<'_>,
    user: Uuid,
    job: Uuid,
    applied: Option<&Applied>,
) -> Result<()> {
    record_application(tx, user, None, Some(job), None, applied).await
}

pub(super) async fn record_membership(
    tx: &mut Tx<'_>,
    user: Uuid,
    subscription: Uuid,
    applied: Option<&Applied>,
) -> Result<()> {
    record_application(tx, user, None, None, Some(subscription), applied).await
}

async fn record_application(
    tx: &mut Tx<'_>,
    user: Uuid,
    order: Option<Uuid>,
    job: Option<Uuid>,
    subscription: Option<Uuid>,
    applied: Option<&Applied>,
) -> Result<()> {
    let entries = match applied {
        Some(promo) if promo.entries.is_empty() => std::slice::from_ref(promo),
        Some(promo) => &promo.entries,
        None => return Ok(()),
    };
    for promo in entries {
        sqlx::query(
            "INSERT INTO commerce_promotion_redemptions(order_id,studio_job_id,membership_subscription_id,promotion_id,user_id,snapshot)
            VALUES($1,$2,$3,$4,$5,$6::jsonb)",
        )
        .bind(order)
        .bind(job)
        .bind(subscription)
        .bind(promo.id)
        .bind(user)
        .bind({
            let mut snapshot = json!(promo);
            snapshot["actor"] = json!(promo.actor);
            snapshot.to_string()
        })
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub(super) async fn record(
    tx: &mut Tx<'_>,
    user: Uuid,
    order: Uuid,
    applied: Option<&Applied>,
) -> Result<()> {
    record_redemption(tx, user, order, applied).await?;
    sqlx::query("DELETE FROM cart_promotion_codes WHERE user_id=$1")
        .bind(user)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) fn priced_lines(
    items: Vec<checkout::Offer>,
    promo: Option<&Applied>,
) -> Vec<checkout::Offer> {
    let Some(promo) = promo else {
        return items;
    };
    let mut result = Vec::new();
    for (mut item, discount) in items.into_iter().zip(&promo.line_discounts) {
        let quantity = i64::from(item.quantity);
        let remaining = item.unit_cents.unwrap_or_default() * quantity - discount;
        let high_quantity = (remaining % quantity) as i32;
        let unit = remaining / quantity;
        if high_quantity > 0 {
            let mut high = item.clone();
            high.unit_cents = Some(unit + 1);
            high.quantity = high_quantity;
            result.push(high);
        }
        item.unit_cents = Some(unit);
        item.quantity -= high_quantity;
        result.push(item);
    }
    result
}

pub(super) async fn paid(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    award_credits(tx, Some(order), None).await
}

pub(super) async fn membership_paid(tx: &mut Tx<'_>, subscription: Uuid) -> Result<()> {
    award_credits(tx, None, Some(subscription)).await
}

async fn award_credits(
    tx: &mut Tx<'_>,
    order: Option<Uuid>,
    subscription: Option<Uuid>,
) -> Result<()> {
    let awards: Vec<(Uuid, Uuid, Uuid, i32)> = sqlx::query_as(
        "SELECT id,user_id,(snapshot->>'actor')::uuid,
        (snapshot->>'credits')::integer FROM commerce_promotion_redemptions
        WHERE (order_id=$1 OR membership_subscription_id=$2)
            AND grant_id IS NULL AND (snapshot->>'credits')::integer>0
        ORDER BY promotion_id",
    )
    .bind(order)
    .bind(subscription)
    .fetch_all(&mut **tx)
    .await?;
    if awards.is_empty() {
        return Ok(());
    }
    studio::cost::policy_lock(tx).await?;
    let reason = if subscription.is_some() {
        "Membership promotion"
    } else {
        "Order promotion"
    };
    for (redemption, user, actor, amount) in awards {
        let grant = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO studio_credit_grants(id,user_id,actor,amount,reason,expires_at)
            VALUES($1,$2,$3,$4,$5,now()+interval '30 days')",
        )
        .bind(grant)
        .bind(user)
        .bind(actor)
        .bind(amount)
        .bind(reason)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE commerce_promotion_redemptions SET grant_id=$2 WHERE id=$1")
            .bind(redemption)
            .bind(grant)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub(super) async fn revoke_if_refunded(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    let grants: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.grant_id FROM commerce_promotion_redemptions r
        JOIN commerce_orders o ON o.id=r.order_id WHERE r.order_id=$1 AND r.grant_id IS NOT NULL
        AND (SELECT coalesce(sum(f.amount_cents),0) FROM commerce_refunds f
             WHERE f.order_id=o.id AND f.status='succeeded')=o.total_cents",
    )
    .bind(order)
    .fetch_all(&mut **tx)
    .await?;
    if !grants.is_empty() {
        studio::cost::policy_lock(tx).await?;
        sqlx::query("UPDATE studio_credit_grants SET revoked_at=now() WHERE id=ANY($1) AND revoked_at IS NULL")
            .bind(&grants).execute(&mut **tx).await?;
    }
    Ok(())
}

pub(super) async fn membership_refunded(tx: &mut Tx<'_>, invoice: &str) -> Result<()> {
    sqlx::query(
        "UPDATE studio_credit_grants g SET revoked_at=now()
        FROM commerce_promotion_redemptions r
        JOIN membership_subscriptions s ON s.id=r.membership_subscription_id
        WHERE s.purchase_promotion_invoice=$1 AND r.grant_id=g.id AND g.revoked_at IS NULL",
    )
    .bind(invoice)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/cart/promotion", get(selected).put(select))
        .route("/api/admin/promotions", get(admin_rules).post(save_rule))
}

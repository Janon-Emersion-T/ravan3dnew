use super::*;
use axum::Extension;
use chrono::{NaiveDate, Utc};
use sqlx::{Postgres, Transaction};

const FINANCE: &str = "manufacturing.finance.manage";
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "Review the invoice state, reference and outstanding balance",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Clone, Copy)]
enum Source {
    Staff,
    Portal,
}

#[derive(Deserialize, Serialize)]
struct Charges {
    manufacturing_cents: i64,
    setup_cents: i64,
    shipping_cents: i64,
    rework_cents: i64,
    cancellation_cents: i64,
}

impl Charges {
    fn total(&self) -> Result<i64> {
        let components = [
            self.manufacturing_cents,
            self.setup_cents,
            self.shipping_cents,
            self.rework_cents,
            self.cancellation_cents,
        ];
        if components
            .iter()
            .any(|amount| !(0..=100_000_000).contains(amount))
        {
            return Err(bad());
        }
        let total = components.iter().sum();
        if !(1..=100_000_000).contains(&total) {
            return Err(bad());
        }
        Ok(total)
    }
}

#[derive(Deserialize)]
struct Invoice {
    id: Uuid,
    reference: String,
    charges: Charges,
    note: String,
}

#[derive(Deserialize)]
struct Decision {
    state: String,
    note: String,
}

#[derive(Deserialize)]
struct Settlement {
    id: Uuid,
    kind: String,
    reference: String,
    amount_cents: i64,
    effective_on: NaiveDate,
    note: String,
}

#[derive(Deserialize)]
struct CreditTransfer {
    id: Uuid,
    source_invoice: Uuid,
    amount_cents: i64,
    note: String,
}

async fn scope(
    db: &PgPool,
    h: &HeaderMap,
    source: Source,
) -> Result<(Tx<'static>, Uuid, Option<Uuid>)> {
    let actor = match source {
        Source::Staff => staff::permission(db, h, FINANCE).await?,
        Source::Portal => customer(db, h).await?.0,
    };
    let mut tx = db.begin().await?;
    let partner = match source {
        Source::Staff => None,
        Source::Portal => Some(portal::scope(&mut tx, actor).await?),
    };
    Ok((tx, actor, partner))
}

async fn assignment_partner(
    tx: &mut Tx<'_>,
    assignment: Uuid,
    partner: Option<Uuid>,
) -> Result<Uuid> {
    sqlx::query_scalar(
        "SELECT f.partner_id FROM manufacturing_assignments a JOIN manufacturing_partner_offers f ON f.id=a.offer_id
         WHERE a.id=$1 AND ($2::uuid IS NULL OR (f.partner_id=$2 AND a.channel='portal')) FOR SHARE OF a",
    )
    .bind(assignment)
    .bind(partner)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

async fn list(
    State(db): State<PgPool>,
    Extension(source): Extension<Source>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
) -> Result<Response> {
    let (mut tx, _, partner) = scope(&db, &h, source).await?;
    assignment_partner(&mut tx, assignment, partner).await?;
    let raw: String = sqlx::query_scalar(
        "SELECT jsonb_build_object('estimated_cents',CASE WHEN $2 THEN (a.cost_snapshot->>'total_cents')::bigint END,
            'credit_sources',CASE WHEN $2 THEN (SELECT coalesce(jsonb_agg(
                jsonb_build_object('id',source.id,'reference',source.reference,'available_cents',-source.balance_cents)
                ORDER BY source.reference,source.id),'[]')
                FROM manufacturing_invoice_balances source JOIN manufacturing_partner_offers offer ON offer.id=a.offer_id
                WHERE source.partner_id=offer.partner_id AND source.state='approved' AND source.balance_cents<0)
                ELSE '[]'::jsonb END,
            'invoices',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',i.id,'reference',i.reference,
                'total_cents',i.total_cents,'charges',i.charges,'note',i.note,'state',i.state,
                'created_at',i.created_at,'decision_note',i.decision_note,
                'payments_cents',i.payments_cents,'credits_cents',i.credits_cents,'applied_cents',i.applied_cents,
                'transferred_cents',i.transferred_cents,'balance_cents',i.balance_cents,'entries',s.entries,
                'transfers',(SELECT coalesce(jsonb_agg(jsonb_build_object('amount_cents',c.amount_cents,
                    'direction',CASE WHEN c.target_invoice=i.id THEN 'received' ELSE 'applied' END,
                    'reference',other.reference,'note',c.note,'created_at',c.created_at)
                    ORDER BY c.created_at,c.id),'[]')
                    FROM manufacturing_credit_transfers c JOIN manufacturing_partner_invoices other
                      ON other.id=CASE WHEN c.target_invoice=i.id THEN c.source_invoice ELSE c.target_invoice END
                    WHERE c.target_invoice=i.id OR c.source_invoice=i.id))
                ORDER BY i.created_at DESC,i.id),'[]')
            FROM manufacturing_invoice_balances i CROSS JOIN LATERAL (
                SELECT coalesce(jsonb_agg(jsonb_build_object('kind',e.kind,'reference',e.reference,'amount_cents',e.amount_cents,
                        'effective_on',e.effective_on,'note',e.note) ORDER BY e.effective_on,e.created_at),'[]') AS entries
                FROM manufacturing_invoice_settlements e WHERE e.invoice_id=i.id
            ) s WHERE i.assignment_id=a.id)
        )::text FROM manufacturing_assignments a WHERE a.id=$1",
    )
    .bind(assignment)
    .bind(partner.is_none())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn submit(
    State(db): State<PgPool>,
    Extension(source): Extension<Source>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Invoice>,
) -> Result<StatusCode> {
    origin(&h)?;
    let reference = addresses::clean(&input.reference, 100, false)?;
    let note = note_text(&input.note, 1000, true)?;
    let amount = input.charges.total()?;
    let charges = json!(input.charges).to_string();
    let (mut tx, actor, partner) = scope(&db, &h, source).await?;
    let supplier = assignment_partner(&mut tx, assignment, partner).await?;
    let result = sqlx::query(
        "INSERT INTO manufacturing_partner_invoices(id,assignment_id,partner_id,reference,charges,total_cents,note,actor)
         VALUES($1,$2,$3,$4,$5::jsonb,$6,$7,$8)
         ON CONFLICT(id) DO UPDATE SET id=excluded.id WHERE
            manufacturing_partner_invoices.assignment_id=excluded.assignment_id
            AND manufacturing_partner_invoices.partner_id=excluded.partner_id
            AND manufacturing_partner_invoices.reference=excluded.reference
            AND manufacturing_partner_invoices.charges=excluded.charges
            AND manufacturing_partner_invoices.note=excluded.note",
    )
    .bind(input.id).bind(assignment).bind(supplier).bind(reference).bind(charges).bind(amount).bind(note).bind(actor)
    .execute(&mut *tx).await;
    let result = match result {
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => return Err(CONFLICT),
        other => other?,
    };
    if result.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decide(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((assignment, invoice)): Path<(Uuid, Uuid)>,
    Json(input): Json<Decision>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor, _) = scope(&db, &h, Source::Staff).await?;
    let note = note_text(&input.note, 1000, input.state == "approved")?;
    let before: String = sqlx::query_scalar(
        "SELECT state FROM manufacturing_partner_invoices WHERE id=$1 AND assignment_id=$2 FOR UPDATE",
    )
    .bind(invoice).bind(assignment).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    if before == input.state {
        return Ok(StatusCode::NO_CONTENT);
    }
    if !matches!(
        (before.as_str(), input.state.as_str()),
        ("submitted", "approved" | "disputed" | "rejected")
            | ("disputed", "approved" | "rejected")
            | ("approved", "disputed")
    ) {
        return Err(CONFLICT);
    }
    if input.state == "rejected"
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM manufacturing_invoice_settlements WHERE invoice_id=$1)
                OR EXISTS(SELECT 1 FROM manufacturing_credit_transfers WHERE source_invoice=$1 OR target_invoice=$1)",
        )
        .bind(invoice)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(CONFLICT);
    }
    sqlx::query("UPDATE manufacturing_partner_invoices SET state=$2,decision_note=$3 WHERE id=$1")
        .bind(invoice)
        .bind(&input.state)
        .bind(&note)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.invoice.decision',
        jsonb_build_object('invoice',$2::uuid,'from',$3::text,'state',$4::text,'note',$5::text))")
        .bind(actor).bind(invoice).bind(before).bind(input.state).bind(note).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn settle(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((assignment, invoice)): Path<(Uuid, Uuid)>,
    Json(input): Json<Settlement>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor, _) = scope(&db, &h, Source::Staff).await?;
    let reference = addresses::clean(&input.reference, 100, false)?;
    let note = note_text(&input.note, 1000, true)?;
    if !matches!(input.kind.as_str(), "credit" | "payment")
        || input.amount_cents <= 0
        || input.effective_on > Utc::now().date_naive()
    {
        return Err(bad());
    }
    let (state,total): (String,i64) = sqlx::query_as(
        "SELECT state,total_cents FROM manufacturing_partner_invoices WHERE id=$1 AND assignment_id=$2 FOR UPDATE",
    )
    .bind(invoice).bind(assignment).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let existing: Option<bool> = sqlx::query_scalar(
        "SELECT invoice_id=$2 AND kind=$3 AND reference=$4 AND amount_cents=$5 AND effective_on=$6 AND note=$7
        FROM manufacturing_invoice_settlements WHERE id=$1",
    )
    .bind(input.id).bind(invoice).bind(&input.kind).bind(&reference).bind(input.amount_cents).bind(input.effective_on).bind(&note)
    .fetch_optional(&mut *tx).await?;
    if let Some(same) = existing {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    if state != "approved" {
        return Err(CONFLICT);
    }
    let (balance, credits): (i64, i64) = sqlx::query_as(
        "SELECT balance_cents,credits_cents FROM manufacturing_invoice_balances WHERE id=$1",
    )
    .bind(invoice)
    .fetch_one(&mut *tx)
    .await?;
    let available = match input.kind.as_str() {
        "credit" => total - credits,
        _ => balance,
    };
    if input.amount_cents > available {
        return Err(CONFLICT);
    }
    let result = sqlx::query(
        "INSERT INTO manufacturing_invoice_settlements(id,invoice_id,kind,reference,amount_cents,effective_on,note,actor)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING",
    )
    .bind(input.id).bind(invoice).bind(input.kind).bind(reference).bind(input.amount_cents).bind(input.effective_on).bind(note)
    .bind(actor).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn transfer(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((assignment, target)): Path<(Uuid, Uuid)>,
    Json(input): Json<CreditTransfer>,
) -> Result<StatusCode> {
    origin(&h)?;
    let (mut tx, actor, _) = scope(&db, &h, Source::Staff).await?;
    let note = note_text(&input.note, 1000, true)?;
    if target == input.source_invoice || !(1..=100_000_000).contains(&input.amount_cents) {
        return Err(bad());
    }
    let locked: Vec<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT id,assignment_id,partner_id,state FROM manufacturing_partner_invoices
         WHERE id IN ($1,$2) ORDER BY id FOR UPDATE",
    )
    .bind(input.source_invoice)
    .bind(target)
    .fetch_all(&mut *tx)
    .await?;
    let to = locked
        .iter()
        .find(|row| row.0 == target && row.1 == assignment)
        .ok_or(MISSING)?;
    let from = locked
        .iter()
        .find(|row| row.0 == input.source_invoice && row.2 == to.2)
        .ok_or(MISSING)?;
    let existing: Option<bool> = sqlx::query_scalar(
        "SELECT partner_id=$2 AND source_invoice=$3 AND target_invoice=$4 AND amount_cents=$5 AND note=$6
         FROM manufacturing_credit_transfers WHERE id=$1",
    ).bind(input.id).bind(to.2).bind(from.0).bind(to.0).bind(input.amount_cents).bind(&note)
        .fetch_optional(&mut *tx).await?;
    if let Some(matches) = existing {
        return if matches {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CONFLICT)
        };
    }
    if to.3 != "approved" || from.3 != "approved" {
        return Err(CONFLICT);
    }
    let permitted:bool=sqlx::query_scalar(
        "SELECT coalesce((SELECT balance_cents<= -$3::bigint FROM manufacturing_invoice_balances WHERE id=$1),false)
            AND coalesce((SELECT balance_cents>=$3 FROM manufacturing_invoice_balances WHERE id=$2),false)",
    ).bind(from.0).bind(to.0).bind(input.amount_cents).fetch_one(&mut *tx).await?;
    if !permitted {
        return Err(CONFLICT);
    }
    let inserted=sqlx::query(
        "INSERT INTO manufacturing_credit_transfers(id,partner_id,source_invoice,target_invoice,amount_cents,note,actor)
         VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
    ).bind(input.id).bind(to.2).bind(from.0).bind(to.0).bind(input.amount_cents).bind(note).bind(actor)
        .execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.credit.transfer',
        jsonb_build_object('transfer',$2::uuid,'source_invoice',$3::uuid,'target_invoice',$4::uuid,'amount_cents',$5::bigint))")
        .bind(actor).bind(input.id).bind(from.0).bind(to.0).bind(input.amount_cents).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn finance_summary(tx: &mut Tx<'_>, partner: Uuid) -> Result<Response> {
    let raw: String = sqlx::query_scalar(
        "WITH entries AS (
            SELECT id,assignment_id,reference,state,total_cents,created_at,payments_cents,credits_cents,
                applied_cents,transferred_cents,balance_cents
            FROM manufacturing_invoice_balances WHERE partner_id=$1
        )
        SELECT jsonb_build_object(
            'approved_expense_cents',coalesce(sum(total_cents-credits_cents) FILTER(WHERE state='approved'),0),
            'outstanding_cents',coalesce(sum(greatest(0,balance_cents)) FILTER(WHERE state='approved'),0),
            'credit_balance_cents',coalesce(sum(greatest(0,-balance_cents)),0),
            'payments_cents',coalesce(sum(payments_cents),0),
            'disputed_cents',coalesce(sum(greatest(0,balance_cents)) FILTER(WHERE state='disputed'),0),
            'recent',(SELECT coalesce(jsonb_agg(to_jsonb(i) ORDER BY i.created_at DESC,i.id),'[]')
                FROM (SELECT * FROM entries ORDER BY created_at DESC,id LIMIT 100) i)
        )::text FROM entries",
    )
    .bind(partner)
    .fetch_one(&mut **tx)
    .await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn partner_history(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let (mut tx, _, partner) = scope(&db, &h, Source::Portal).await?;
    let summary = finance_summary(&mut tx, partner.ok_or(MISSING)?).await?;
    tx.commit().await?;
    Ok(summary)
}

async fn staff_history(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
) -> Result<Response> {
    let (mut tx, _, _) = scope(&db, &h, Source::Staff).await?;
    let summary = finance_summary(&mut tx, partner).await?;
    tx.commit().await?;
    Ok(summary)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/invoices",
            get(list).post(submit),
        )
        .layer(Extension(Source::Staff))
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/invoices/{invoice}/decision",
            post(decide),
        )
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/invoices/{invoice}/settlements",
            post(settle),
        )
        .route(
            "/api/admin/manufacturing/assignments/{assignment}/invoices/{invoice}/credit-transfers",
            post(transfer),
        )
        .route(
            "/api/admin/manufacturing/partners/{partner}/finance",
            get(staff_history),
        )
        .route("/api/manufacturing/partner/finance", get(partner_history))
        .merge(
            Router::new()
                .route(
                    "/api/manufacturing/partner/assignments/{assignment}/invoices",
                    get(list).post(submit),
                )
                .layer(Extension(Source::Portal)),
        )
}

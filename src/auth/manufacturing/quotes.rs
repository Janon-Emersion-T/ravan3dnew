use super::*;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

mod partner;
mod selection;
mod staff_api;

const MANAGE_QUOTES: &str = "manufacturing.quotes.manage";
const CLOSED: Error = Error(
    StatusCode::CONFLICT,
    "The quotation request or response is no longer open",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize, Serialize)]
struct Specification {
    technology: String,
    material: String,
    color: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    additional_colors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tolerance_microns: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minimum_feature_microns: Option<i32>,
    finish: String,
    width_mm: i32,
    depth_mm: i32,
    height_mm: i32,
    quantity: i32,
    province: String,
    destination: String,
    instructions: String,
}

impl Specification {
    fn palette(&self) -> Vec<String> {
        self.additional_colors
            .iter()
            .map(|color| color.to_lowercase())
            .chain((!self.color.is_empty()).then(|| self.color.to_lowercase()))
            .collect()
    }

    fn validate(mut self) -> Result<Self> {
        self.technology = addresses::clean(&self.technology, 80, false)?;
        self.material = addresses::clean(&self.material, 80, false)?;
        self.color = addresses::clean(&self.color, 80, true)?;
        normalize_palette(&self.color, &mut self.additional_colors)?;
        if self
            .tolerance_microns
            .is_some_and(|value| !(1..=100000).contains(&value))
            || self
                .minimum_feature_microns
                .is_some_and(|value| !(1..=100000).contains(&value))
        {
            return Err(bad());
        }
        self.finish = addresses::clean(&self.finish, 80, true)?;
        self.instructions = note_text(&self.instructions, 1500, true)?;
        if !addresses::province(&self.province)
            || !matches!(self.destination.as_str(), "ravan" | "direct" | "collection")
            || !(1..=10000).contains(&self.quantity)
            || [self.width_mm, self.depth_mm, self.height_mm]
                .iter()
                .any(|mm| !(1..=100000).contains(mm))
        {
            return Err(bad());
        }
        Ok(self)
    }
}

#[derive(Deserialize, Serialize)]
struct Terms {
    unit_cents: i64,
    setup_cents: i64,
    shipping_cents: i64,
    weight_g: i32,
    print_minutes: i32,
    completes_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    restrictions: String,
}

impl Terms {
    fn validate(&mut self, quantity: i64, now: DateTime<Utc>) -> Result<i64> {
        self.restrictions = note_text(&self.restrictions, 1500, true)?;
        if [self.unit_cents, self.setup_cents, self.shipping_cents]
            .iter()
            .any(|c| !(0..=100000000).contains(c))
            || !(1..=1000000).contains(&self.weight_g)
            || !(1..=525600).contains(&self.print_minutes)
            || self.completes_at <= now
            || self.completes_at > now + chrono::Duration::days(365)
            || self.expires_at <= now
            || self.expires_at > self.completes_at
        {
            return Err(bad());
        }
        let total = self.unit_cents * quantity + self.setup_cents + self.shipping_cents;
        if total > 100000000 {
            return Err(bad());
        }
        Ok(total)
    }
}

#[derive(FromRow)]
struct Invitation {
    request_id: Uuid,
    state: String,
    expires_at: DateTime<Utc>,
    declined: bool,
    quantity: i64,
}

impl Invitation {
    fn require_open(&self) -> Result<()> {
        if self.state != "open" || self.declined || self.expires_at <= Utc::now() {
            Err(CLOSED)
        } else {
            Ok(())
        }
    }
}

// Lock the request before making a response, approval or cancellation visible.
async fn invitation(tx: &mut Tx<'_>, id: Uuid, partner: Option<Uuid>) -> Result<Invitation> {
    sqlx::query_as("SELECT r.id AS request_id,r.state,r.expires_at,i.declined_at IS NOT NULL AS declined,
        (r.specification->>'quantity')::bigint AS quantity
        FROM manufacturing_quote_invitations i JOIN manufacturing_quote_requests r ON r.id=i.request_id
        WHERE i.id=$1 AND ($2::uuid IS NULL OR i.partner_id=$2) FOR UPDATE OF r,i")
        .bind(id).bind(partner).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

#[derive(Deserialize)]
struct Message {
    body: String,
}

async fn add_message(
    tx: &mut Tx<'_>,
    id: Uuid,
    actor: Uuid,
    side: &str,
    input: Message,
) -> Result<()> {
    let text = note_text(&input.body, 1500, false)?;
    sqlx::query("INSERT INTO manufacturing_quote_messages(invitation_id,actor,side,body) VALUES($1,$2,$3,$4)")
        .bind(id).bind(actor).bind(side).bind(text).execute(&mut **tx).await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .merge(staff_api::routes())
        .merge(partner::routes())
        .merge(selection::routes())
}

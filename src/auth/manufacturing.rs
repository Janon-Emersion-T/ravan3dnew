use super::*;
use axum::extract::Path;
use serde::Serialize;

mod correspondence;
mod documents;
mod finance;
mod manual;
mod portal;
pub(super) mod pricing;
pub(super) mod quality;
mod quotes;
mod shipments;
mod workflow;

const MANAGE: &str = "manufacturing.partners.manage";

fn note_text(input: &str, max: usize, empty: bool) -> Result<String> {
    let value = input.trim().replace("\r\n", "\n");
    if value.len() > max
        || (!empty && value.is_empty())
        || value
            .chars()
            .any(|character| character.is_control() && character != '\n')
    {
        return Err(bad());
    }
    Ok(value)
}
const MISSING: Error = Error(
    StatusCode::NOT_FOUND,
    "Manufacturing partner record unavailable",
);

#[derive(Deserialize, Serialize)]
struct Company {
    id: Uuid,
    company: String,
    contact: String,
    email: String,
    phone: String,
    enabled: bool,
    priority: i32,
    payment_terms_days: i32,
    quality_standard: String,
    availability_note: String,
}

#[derive(Deserialize, Serialize)]
struct Location {
    id: Uuid,
    label: String,
    address: String,
    regions: Vec<String>,
    enabled: bool,
    ships_to_ravan: bool,
    ships_direct: bool,
    allows_collection: bool,
    shipping_note: String,
}

fn single_color() -> i32 {
    1
}

fn normalize_palette(primary: &str, extra: &mut Vec<String>) -> Result<()> {
    if extra.len() > 7 || (!extra.is_empty() && primary.is_empty()) {
        return Err(bad());
    }
    let mut seen = std::collections::HashSet::from([primary.to_lowercase()]);
    for color in extra {
        *color = addresses::clean(color, 80, false)?;
        if !seen.insert(color.to_lowercase()) {
            return Err(bad());
        }
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Offer {
    id: Uuid,
    location_id: Uuid,
    technology: String,
    material: String,
    color: String,
    #[serde(default)]
    additional_colors: Vec<String>,
    #[serde(default = "single_color")]
    max_colors: i32,
    tolerance_microns: Option<i32>,
    minimum_feature_microns: Option<i32>,
    finish: String,
    width_mm: i32,
    depth_mm: i32,
    height_mm: i32,
    unit_cents: i64,
    setup_cents: i64,
    shipping_cents: i64,
    min_quantity: i32,
    turnaround_days: i32,
    restrictions: String,
    enabled: bool,
}

#[derive(Deserialize, Serialize)]
struct Performance {
    category: String,
    note: String,
}

async fn companies(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, MANAGE).await?;
    let data:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(jsonb_build_object(
        'id',p.id,'company',p.company,'enabled',p.enabled,'priority',p.priority) ORDER BY priority DESC,company),'[]')::text
        FROM manufacturing_partners p").fetch_one(&db).await?;
    Ok(delivery::private(delivery::decode(&data)?))
}

async fn detail(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response> {
    staff::permission(&db, &h, MANAGE).await?;
    let data:String=sqlx::query_scalar("SELECT jsonb_build_object('partner',to_jsonb(p)-'updated_by',
        'locations',(SELECT coalesce(jsonb_agg(to_jsonb(l) ORDER BY label,id),'[]')
            FROM manufacturing_partner_locations l WHERE l.partner_id=p.id),
        'offers',(SELECT coalesce(jsonb_agg(to_jsonb(o) ORDER BY technology,material,id),'[]')
            FROM manufacturing_partner_offers o WHERE o.partner_id=p.id),
        'performance',(SELECT coalesce(jsonb_agg(to_jsonb(f)-'actor' ORDER BY created_at DESC),'[]')
            FROM (SELECT * FROM manufacturing_partner_performance WHERE partner_id=p.id ORDER BY created_at DESC LIMIT 50) f)
        )::text FROM manufacturing_partners p WHERE id=$1").bind(id).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok(delivery::private(delivery::decode(&data)?))
}

async fn save_company(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut data): Json<Company>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE).await?;
    data.company = addresses::clean(&data.company, 140, false)?;
    data.contact = addresses::clean(&data.contact, 120, false)?;
    data.email = email(&data.email)?;
    data.phone = addresses::clean(&data.phone, 50, true)?;
    data.quality_standard = note_text(&data.quality_standard, 1500, true)?;
    data.availability_note = note_text(&data.availability_note, 500, true)?;
    if !(0..=10000).contains(&data.priority) || !(0..=365).contains(&data.payment_terms_days) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO manufacturing_partners(id,company,contact,email,phone,enabled,priority,payment_terms_days,
        quality_standard,availability_note,updated_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
        ON CONFLICT(id) DO UPDATE SET company=excluded.company,contact=excluded.contact,email=excluded.email,
        phone=excluded.phone,enabled=excluded.enabled,priority=excluded.priority,payment_terms_days=excluded.payment_terms_days,
        quality_standard=excluded.quality_standard,availability_note=excluded.availability_note,updated_by=excluded.updated_by,updated_at=now()")
        .bind(data.id).bind(data.company).bind(data.contact).bind(data.email).bind(data.phone).bind(data.enabled)
        .bind(data.priority).bind(data.payment_terms_days).bind(data.quality_standard).bind(data.availability_note)
        .bind(actor).execute(&mut *tx).await?;
    audit(&mut tx, actor, data.id, "company", data.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_location(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
    Json(mut data): Json<Location>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE).await?;
    data.label = addresses::clean(&data.label, 100, false)?;
    data.address = addresses::clean(&data.address, 350, false)?;
    data.shipping_note = note_text(&data.shipping_note, 500, true)?;
    if data.regions.len() > 13 || data.regions.iter().any(|code| !addresses::province(code)) {
        return Err(bad());
    }
    data.regions.sort_unstable();
    data.regions.dedup();
    let mut tx = db.begin().await?;
    let rows=sqlx::query("INSERT INTO manufacturing_partner_locations(id,partner_id,label,address,regions,enabled,
        ships_to_ravan,ships_direct,allows_collection,shipping_note)
        SELECT $1,p.id,$3,$4,$5::text[]::ca_province[],$6,$7,$8,$9,$10 FROM manufacturing_partners p WHERE p.id=$2
        ON CONFLICT(id) DO UPDATE SET label=excluded.label,address=excluded.address,regions=excluded.regions,
        enabled=excluded.enabled,ships_to_ravan=excluded.ships_to_ravan,ships_direct=excluded.ships_direct,
        allows_collection=excluded.allows_collection,shipping_note=excluded.shipping_note
        WHERE manufacturing_partner_locations.partner_id=excluded.partner_id")
        .bind(data.id).bind(partner).bind(data.label).bind(data.address).bind(data.regions).bind(data.enabled)
        .bind(data.ships_to_ravan).bind(data.ships_direct).bind(data.allows_collection).bind(data.shipping_note)
        .execute(&mut *tx).await?;
    if rows.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(&mut tx, actor, partner, "location", data.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_offer(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
    Json(mut data): Json<Offer>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE).await?;
    data.technology = addresses::clean(&data.technology, 80, false)?;
    data.material = addresses::clean(&data.material, 80, false)?;
    data.color = addresses::clean(&data.color, 80, true)?;
    normalize_palette(&data.color, &mut data.additional_colors)?;
    if !(1..=data.additional_colors.len() as i32 + 1).contains(&data.max_colors)
        || data
            .tolerance_microns
            .is_some_and(|value| !(1..=100000).contains(&value))
        || data
            .minimum_feature_microns
            .is_some_and(|value| !(1..=100000).contains(&value))
    {
        return Err(bad());
    }
    data.finish = addresses::clean(&data.finish, 80, true)?;
    data.restrictions = note_text(&data.restrictions, 1500, true)?;
    if [data.width_mm, data.depth_mm, data.height_mm]
        .iter()
        .any(|mm| !(1..=100000).contains(mm))
        || [data.unit_cents, data.setup_cents, data.shipping_cents]
            .iter()
            .any(|cost| !(0..=1_000_000_000).contains(cost))
        || !(1..=10000).contains(&data.min_quantity)
        || !(1..=365).contains(&data.turnaround_days)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let rows=sqlx::query("INSERT INTO manufacturing_partner_offers(id,partner_id,location_id,technology,material,color,finish,
        width_mm,depth_mm,height_mm,unit_cents,setup_cents,shipping_cents,min_quantity,turnaround_days,restrictions,enabled,additional_colors,max_colors,tolerance_microns,minimum_feature_microns)
        SELECT $1,l.partner_id,l.id,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21
        FROM manufacturing_partner_locations l WHERE l.partner_id=$2 AND l.id=$3
        ON CONFLICT(id) DO UPDATE SET location_id=excluded.location_id,technology=excluded.technology,material=excluded.material,
        color=excluded.color,finish=excluded.finish,width_mm=excluded.width_mm,depth_mm=excluded.depth_mm,height_mm=excluded.height_mm,
        unit_cents=excluded.unit_cents,setup_cents=excluded.setup_cents,shipping_cents=excluded.shipping_cents,
        min_quantity=excluded.min_quantity,turnaround_days=excluded.turnaround_days,restrictions=excluded.restrictions,
        enabled=excluded.enabled,additional_colors=excluded.additional_colors,max_colors=excluded.max_colors,
        tolerance_microns=excluded.tolerance_microns,minimum_feature_microns=excluded.minimum_feature_microns WHERE manufacturing_partner_offers.partner_id=excluded.partner_id")
        .bind(data.id).bind(partner).bind(data.location_id).bind(data.technology).bind(data.material)
        .bind(data.color).bind(data.finish).bind(data.width_mm).bind(data.depth_mm).bind(data.height_mm).bind(data.unit_cents)
        .bind(data.setup_cents).bind(data.shipping_cents).bind(data.min_quantity).bind(data.turnaround_days).bind(data.restrictions)
        .bind(data.enabled).bind(data.additional_colors).bind(data.max_colors)
        .bind(data.tolerance_microns).bind(data.minimum_feature_microns).execute(&mut *tx).await?;
    if rows.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(&mut tx, actor, partner, "offer", data.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn note(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(partner): Path<Uuid>,
    Json(mut input): Json<Performance>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, MANAGE).await?;
    input.note = note_text(&input.note, 1000, false)?;
    if !matches!(
        input.category.as_str(),
        "quality" | "on_time" | "late" | "rework" | "reliability"
    ) {
        return Err(bad());
    }
    let id = Uuid::new_v4();
    let mut tx = db.begin().await?;
    let rows = sqlx::query(
        "INSERT INTO manufacturing_partner_performance(id,partner_id,actor,category,note)
        SELECT $1,p.id,$3,$4,$5 FROM manufacturing_partners p WHERE p.id=$2",
    )
    .bind(id)
    .bind(partner)
    .bind(actor)
    .bind(input.category)
    .bind(input.note)
    .execute(&mut *tx)
    .await?;
    if rows.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(&mut tx, actor, partner, "performance", id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: Uuid,
    partner: Uuid,
    section: &str,
    id: Uuid,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.partner.save',
        jsonb_build_object('partner',$2::uuid,'section',$3::text,'id',$4::uuid))",
    )
    .bind(actor)
    .bind(partner)
    .bind(section)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/partners",
            get(companies).post(save_company),
        )
        .route("/api/admin/manufacturing/partners/{partner}", get(detail))
        .route(
            "/api/admin/manufacturing/partners/{partner}/locations",
            post(save_location),
        )
        .route(
            "/api/admin/manufacturing/partners/{partner}/offers",
            post(save_offer),
        )
        .route(
            "/api/admin/manufacturing/partners/{partner}/performance",
            post(note),
        )
        .merge(manual::routes())
        .merge(portal::routes())
        .merge(quotes::routes())
        .merge(pricing::routes())
        .merge(workflow::routes())
        .merge(quality::routes())
        .merge(shipments::routes())
        .merge(finance::routes())
        .merge(documents::routes())
        .merge(correspondence::routes())
}

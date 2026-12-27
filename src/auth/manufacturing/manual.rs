use super::*;
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

const ASSIGN: &str = "manufacturing.assign";
const CONFLICT: Error = Error(
    StatusCode::CONFLICT,
    "The order line or partner capability cannot use that manufacturing action",
);
type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Deserialize)]
struct Issue {
    key: Uuid,
    offer_id: Uuid,
    destination: String,
    instruction: String,
    channel: Option<String>,
    #[serde(default)]
    share_approved_file: bool,
}

#[derive(Deserialize)]
struct Transition {
    state: String,
    note: String,
}

#[derive(FromRow)]
struct Line {
    order_id: Uuid,
    quantity: i32,
    specification: String,
    delivery_method: String,
    province: Option<String>,
    shareable: bool,
    quoted_offer: Option<Uuid>,
    approved_cost: Option<String>,
}

#[derive(FromRow)]
struct OfferSnapshot {
    partner: String,
    location: String,
    technology: String,
    material: String,
    finish: String,
    color: String,
    width_mm: i32,
    depth_mm: i32,
    height_mm: i32,
    unit_cents: i64,
    setup_cents: i64,
    shipping_cents: i64,
    turnaround_days: i32,
}

async fn lines(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    staff::permission(&db, &h, ASSIGN).await?;
    let data:String=sqlx::query_scalar("SELECT jsonb_build_object('status',o.status,
        'items',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'quantity',coalesce((l.specification->>'manufacturing_quantity')::integer,l.quantity),
         'name',coalesce(l.specification->>'name',l.origin),'assignments',
            (SELECT coalesce(jsonb_agg(jsonb_build_object('id',a.id,'state',a.state,'channel',a.channel,'cost',a.cost_snapshot,
                'destination',a.destination,'events',
                (SELECT coalesce(jsonb_agg(jsonb_build_object('state',e.state,'note',e.note,'at',e.recorded_at)
                    ORDER BY e.id),'[]') FROM manufacturing_assignment_events e WHERE e.assignment_id=a.id))
             ORDER BY a.issued_at DESC),'[]')
             FROM manufacturing_requests r JOIN manufacturing_assignments a ON a.request_id=r.id WHERE r.order_line_id=l.id))
         ORDER BY l.id),'[]') FROM commerce_order_lines l WHERE l.order_id=o.id
         AND (l.origin IN ('catalog_customized','studio_model') OR (l.origin IN ('catalog_product','catalog_variant') AND l.specification->>'made_to_order'='true')))
        )::text FROM commerce_orders o WHERE o.id=$1").bind(order).fetch_optional(&db).await?.ok_or(MISSING)?;
    Ok(delivery::private(delivery::decode(&data)?))
}

async fn options(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, ASSIGN).await?;
    let data: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id',o.id,
        'name',p.company||' / '||l.label||' / '||o.technology||' '||o.material||' '||o.color)
        ORDER BY p.priority DESC,p.company,l.label,o.technology,o.material),'[]')::text
        FROM manufacturing_partner_offers o JOIN manufacturing_partners p ON p.id=o.partner_id
        JOIN manufacturing_partner_locations l ON l.id=o.location_id
        WHERE o.enabled AND p.enabled AND l.enabled",
    )
    .fetch_one(&db)
    .await?;
    Ok(delivery::private(delivery::decode(&data)?))
}

async fn order_line(tx: &mut Tx<'_>, order: Uuid, line: Uuid) -> Result<Line> {
    let status:Option<String>=sqlx::query_scalar("SELECT status FROM commerce_orders WHERE id=$1
        AND (total_cents=0 OR total_cents>(SELECT coalesce(sum(amount_cents),0) FROM commerce_refunds
             WHERE order_id=$1 AND status='succeeded')) FOR UPDATE")
        .bind(order).fetch_optional(&mut **tx).await?;
    if status.as_deref() != Some("paid") {
        return Err(CONFLICT);
    }
    sqlx::query_as("SELECT l.order_id,coalesce((l.specification->>'manufacturing_quantity')::integer,l.quantity) AS quantity,
        l.specification::text,o.delivery_method,
        o.delivery_snapshot#>>'{shipping_address,province}' AS province,
        (l.origin='studio_model' AND EXISTS(SELECT 1 FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
          JOIN studio_files f ON f.id=v.file_id AND f.project_id=p.id
          WHERE v.id=l.studio_version_id AND p.state<>'deleted' AND f.kind IN ('uploaded','generated','design')
            AND f.mime='model/gltf-binary' AND (SELECT decision FROM studio_reviews WHERE version_id=v.id
                ORDER BY id DESC LIMIT 1)='approved')) AS shareable,i.offer_id AS quoted_offer,
        mp.snapshot->>'partner_quote' AS approved_cost
        FROM commerce_order_lines l JOIN commerce_orders o ON o.id=l.order_id
        LEFT JOIN studio_manufacturing_prices mp ON mp.quote_id=o.studio_quote_id
        LEFT JOIN manufacturing_approved_quotes aq ON aq.request_id=mp.approval_id
        LEFT JOIN manufacturing_quote_invitations i ON i.id=aq.invitation_id
        WHERE l.id=$1 AND l.order_id=$2
        AND (l.origin IN ('catalog_customized','studio_model') OR (l.origin IN ('catalog_product','catalog_variant') AND l.specification->>'made_to_order'='true'))")
        .bind(line).bind(order).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

fn fits(spec: &Value, offer: &OfferSnapshot) -> bool {
    let spec = spec
        .get("specification")
        .or_else(|| spec.get("requested"))
        .unwrap_or(spec);
    let matches_material = [
        ("material", offer.material.as_str()),
        ("color", offer.color.as_str()),
    ]
    .into_iter()
    .all(|(key, configured)| {
        spec.get(key)
            .and_then(Value::as_str)
            .is_none_or(|expected| {
                expected.trim().is_empty() || expected.trim().eq_ignore_ascii_case(configured)
            })
    });
    matches_material
        && [
            ("width_mm", offer.width_mm),
            ("depth_mm", offer.depth_mm),
            ("height_mm", offer.height_mm),
        ]
        .into_iter()
        .all(|(key, limit)| {
            spec.get(key)
                .and_then(Value::as_f64)
                .is_none_or(|size| size <= f64::from(limit))
        })
}

async fn issue(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((order, line)): Path<(Uuid, Uuid)>,
    Json(input): Json<Issue>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, ASSIGN).await?;
    let instruction = note_text(&input.instruction, 1000, true)?;
    if !matches!(
        input.destination.as_str(),
        "ravan" | "direct" | "collection"
    ) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let work = order_line(&mut tx, order, line).await?;
    let channel = input.channel.as_deref().unwrap_or("manual");
    if !matches!(channel, "manual" | "portal")
        || (input.share_approved_file && (channel != "portal" || !work.shareable))
    {
        return Err(CONFLICT);
    }
    let previous:Option<(Uuid,Uuid,String,String,String,bool)>=sqlx::query_as("SELECT r.order_line_id,a.offer_id,a.destination,a.instruction,a.channel,a.share_approved_file
        FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id WHERE a.id=$1")
        .bind(input.key).fetch_optional(&mut *tx).await?;
    if let Some((prior_line, offer, destination, note, prior_channel, shared)) = previous {
        if prior_line != line
            || offer != input.offer_id
            || destination != input.destination
            || note != instruction
            || prior_channel != channel
            || shared != input.share_approved_file
        {
            return Err(CONFLICT);
        }
        return Ok(delivery::private(json!({"id":input.key})));
    }
    let offer:OfferSnapshot=sqlx::query_as("SELECT p.company AS partner,l.label AS location,o.technology,o.material,o.finish,o.color,
        o.width_mm,o.depth_mm,o.height_mm,o.unit_cents,o.setup_cents,o.shipping_cents,o.turnaround_days
        FROM manufacturing_partner_offers o JOIN manufacturing_partners p ON p.id=o.partner_id
        JOIN manufacturing_partner_locations l ON l.id=o.location_id
        WHERE o.id=$1 AND o.enabled AND p.enabled AND l.enabled AND o.min_quantity<=$2
        AND ($6='manual' OR EXISTS(SELECT 1 FROM manufacturing_partner_accounts a WHERE a.partner_id=p.id AND a.enabled))
        AND CASE $3 WHEN 'direct' THEN l.ships_direct AND $4='shipping' AND $5::text=ANY(l.regions::text[])
            WHEN 'collection' THEN l.allows_collection AND $4='collection' ELSE l.ships_to_ravan END
        FOR SHARE OF o,p,l")
        .bind(input.offer_id).bind(work.quantity).bind(&input.destination)
        .bind(&work.delivery_method).bind(&work.province).bind(channel).fetch_optional(&mut *tx).await?.ok_or(CONFLICT)?;
    let spec: Value = delivery::decode(&work.specification)?;
    let committed = work
        .approved_cost
        .as_deref()
        .map(delivery::decode)
        .transpose()?;
    if let Some(approved) = committed.as_ref() {
        if work.quoted_offer != Some(input.offer_id)
            || approved["specification"]["destination"] != input.destination
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "Use the partner capability and destination on the accepted quotation",
            ));
        }
    } else if !fits(&spec, &offer) {
        return Err(CONFLICT);
    }
    let request:Uuid=sqlx::query_scalar("INSERT INTO manufacturing_requests(id,order_line_id,order_id,quantity,specification,created_by)
        VALUES($1,$2,$3,$4,$5::jsonb,$6) ON CONFLICT(order_line_id) DO UPDATE SET order_line_id=excluded.order_line_id RETURNING id")
        .bind(Uuid::new_v4()).bind(line).bind(work.order_id).bind(work.quantity).bind(&work.specification).bind(actor)
        .fetch_one(&mut *tx).await?;
    let mut cost = json!({"currency":"CAD","partner":offer.partner,"location":offer.location,"technology":offer.technology,
        "material":offer.material,"color":offer.color,"finish":offer.finish,"unit_cents":offer.unit_cents,
        "setup_cents":offer.setup_cents,"shipping_cents":offer.shipping_cents,"turnaround_days":offer.turnaround_days,
        "total_cents":offer.unit_cents*i64::from(work.quantity)+offer.setup_cents+offer.shipping_cents});
    if let Some(approved) = committed {
        cost = json!({"currency":"CAD","partner":approved["capability"]["company"],"location":approved["capability"]["location"],
          "technology":approved["specification"]["technology"],"material":approved["specification"]["material"],
          "color":approved["specification"]["color"],"finish":approved["specification"]["finish"],
          "total_cents":approved["total_cents"],"unit_cents":approved["terms"]["unit_cents"],"setup_cents":approved["terms"]["setup_cents"],
          "shipping_cents":approved["terms"]["shipping_cents"],"completes_at":approved["terms"]["completes_at"],
          "quote_revision":approved["revision"]});
    }
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_assignments(id,request_id,offer_id,channel,destination,state,
        cost_snapshot,instruction,issued_by,share_approved_file) VALUES($1,$2,$3,$8,$4,'issued',$5::jsonb,$6,$7,$9)
        ON CONFLICT DO NOTHING",
    )
    .bind(input.key)
    .bind(request)
    .bind(input.offer_id)
    .bind(input.destination)
    .bind(cost.to_string())
    .bind(&instruction)
    .bind(actor)
    .bind(channel)
    .bind(input.share_approved_file)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    add_event(&mut tx, input.key, "issued", &instruction, actor).await?;
    tx.commit().await?;
    Ok(delivery::private(json!({"id":input.key})))
}

async fn advance(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<Transition>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, ASSIGN).await?;
    let note = note_text(&input.note, 1000, true)?;
    let mut tx = db.begin().await?;
    let state: String =
        sqlx::query_scalar("SELECT state FROM manufacturing_assignments WHERE id=$1 FOR UPDATE")
            .bind(assignment)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(MISSING)?;
    if state == input.state {
        return Ok(StatusCode::NO_CONTENT);
    }
    let valid = matches!(
        (state.as_str(), input.state.as_str()),
        ("issued", "accepted" | "rejected" | "cancelled")
            | ("accepted", "printing" | "cancelled")
            | ("printing", "quality_check" | "cancelled")
            | ("quality_check", "ready" | "printing" | "cancelled")
            | ("ready", "completed" | "cancelled")
    );
    if !valid || (matches!(input.state.as_str(), "rejected" | "cancelled") && note.is_empty()) {
        return Err(CONFLICT);
    }
    sqlx::query("UPDATE manufacturing_assignments SET state=$2,updated_at=now() WHERE id=$1")
        .bind(assignment)
        .bind(&input.state)
        .execute(&mut *tx)
        .await?;
    add_event(&mut tx, assignment, &input.state, &note, actor).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn add_event(
    tx: &mut Tx<'_>,
    id: Uuid,
    state: &str,
    note: &str,
    actor: Uuid,
) -> Result<()> {
    sqlx::query("INSERT INTO manufacturing_assignment_events(assignment_id,state,note,actor) VALUES($1,$2,$3,$4)")
        .bind(id).bind(state).bind(note).bind(actor).execute(&mut **tx).await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/manufacturing/offers", get(options))
        .route("/api/admin/manufacturing/orders/{order}", get(lines))
        .route(
            "/api/admin/manufacturing/orders/{order}/lines/{line}",
            post(issue),
        )
        .route(
            "/api/admin/manufacturing/assignments/{assignment}",
            post(advance),
        )
}

use super::*;
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};

const ASSIGN: &str = "manufacturing.assign";
const REASSIGN: &str = "manufacturing.reassign";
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
    replaces_assignment_id: Option<Uuid>,
    reassignment_reason: Option<String>,
}

#[derive(FromRow)]
struct ExistingIssue {
    order_line_id: Uuid,
    offer_id: Uuid,
    destination: String,
    instruction: String,
    channel: String,
    share_approved_file: bool,
    replaces_assignment_id: Option<Uuid>,
    reassignment_reason: Option<String>,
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
    regions: Vec<String>,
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
    let actor = staff::permission(&db, &h, ASSIGN).await?;
    let data:String=sqlx::query_scalar("SELECT jsonb_build_object('status',o.status,
        'items',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'quantity',coalesce((l.specification->>'manufacturing_quantity')::integer,l.quantity),
         'name',coalesce(l.specification->>'name',l.origin),'assignments',
            (SELECT coalesce(jsonb_agg(jsonb_build_object('id',a.id,'state',a.state,'channel',a.channel,'cost',a.cost_snapshot,
                'destination',a.destination,'replaces_assignment_id',a.replaces_assignment_id,
                'unread_messages',(SELECT count(*) FROM manufacturing_assignment_messages m WHERE m.assignment_id=a.id
                    AND m.side='partner' AND m.sequence>coalesce((SELECT through FROM manufacturing_message_reads rr
                    WHERE rr.assignment_id=a.id AND rr.user_id=$2),0)),
                'reassignment_reason',a.reassignment_reason,'estimated_completion',a.estimated_completion,'revision',a.progress_revision,
                'next',CASE WHEN a.state='ready' AND EXISTS(SELECT 1 FROM manufacturing_shipments s WHERE s.assignment_id=a.id)
                    THEN ARRAY[]::text[] ELSE manufacturing_available_stages(a.state,false) END,'events',
                (SELECT coalesce(jsonb_agg(jsonb_build_object('state',e.state,'note',e.note,'at',e.recorded_at,'estimated_completion',e.estimated_completion)
                    ORDER BY e.id),'[]') FROM manufacturing_assignment_events e WHERE e.assignment_id=a.id))
             ORDER BY a.issued_at DESC),'[]')
             FROM manufacturing_requests r JOIN manufacturing_assignments a ON a.request_id=r.id WHERE r.order_line_id=l.id))
         ORDER BY l.id),'[]') FROM commerce_order_lines l WHERE l.order_id=o.id
         AND (l.origin IN ('catalog_customized','studio_model') OR (l.origin IN ('catalog_product','catalog_variant') AND l.specification->>'made_to_order'='true')))
        )::text FROM commerce_orders o WHERE o.id=$1").bind(order).bind(actor).fetch_optional(&db).await?.ok_or(MISSING)?;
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
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM commerce_orders WHERE id=$1 FOR UPDATE")
            .bind(order)
            .fetch_optional(&mut **tx)
            .await?;
    if status.as_deref() != Some("paid") || orders::fulfillment_held(tx, order).await? {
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
    let matches_capability = [
        ("technology", offer.technology.as_str()),
        ("material", offer.material.as_str()),
        ("color", offer.color.as_str()),
        ("finish", offer.finish.as_str()),
    ]
    .into_iter()
    .all(|(key, configured)| {
        spec.get(key)
            .and_then(Value::as_str)
            .is_none_or(|expected| {
                expected.trim().is_empty() || expected.trim().eq_ignore_ascii_case(configured)
            })
    });
    matches_capability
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
    let reason = input
        .reassignment_reason
        .as_deref()
        .map(|note| note_text(note, 1000, false))
        .transpose()?;
    if reason.is_some() != input.replaces_assignment_id.is_some() {
        return Err(bad());
    }
    if input.replaces_assignment_id.is_some() {
        staff::permission(&db, &h, REASSIGN).await?;
    }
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
    let previous: Option<ExistingIssue> = sqlx::query_as(
        "SELECT r.order_line_id,a.offer_id,a.destination,a.instruction,a.channel,a.share_approved_file,
            a.replaces_assignment_id,a.reassignment_reason
        FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id WHERE a.id=$1",
    )
    .bind(input.key).fetch_optional(&mut *tx).await?;
    if let Some(previous) = previous {
        if previous.order_line_id != line
            || previous.offer_id != input.offer_id
            || previous.destination != input.destination
            || previous.instruction != instruction
            || previous.channel != channel
            || previous.share_approved_file != input.share_approved_file
            || previous.replaces_assignment_id != input.replaces_assignment_id
            || previous.reassignment_reason != reason
        {
            return Err(CONFLICT);
        }
        return Ok(delivery::private(json!({"id":input.key})));
    }
    if let Some(prior) = input.replaces_assignment_id {
        let eligible: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM manufacturing_assignments a
                JOIN manufacturing_requests r ON r.id=a.request_id
                WHERE a.id=$1 AND r.order_line_id=$2 AND a.state IN ('rejected','cancelled')
                AND NOT EXISTS(SELECT 1 FROM manufacturing_shipments s WHERE s.assignment_id=a.id)
                AND NOT EXISTS(SELECT 1 FROM manufacturing_assignments successor WHERE successor.replaces_assignment_id=a.id))",
        )
        .bind(prior).bind(line).fetch_one(&mut *tx).await?;
        if !eligible {
            return Err(CONFLICT);
        }
    }
    let offer:OfferSnapshot=sqlx::query_as("SELECT p.company AS partner,l.label AS location,l.regions::text[] AS regions,o.technology,o.material,o.finish,o.color,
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
    let approved_capability = work.quoted_offer == Some(input.offer_id);
    if let Some(approved) = committed.as_ref() {
        let requirements = &approved["specification"];
        let meets_requirements = fits(requirements, &offer)
            && requirements["province"]
                .as_str()
                .is_some_and(|province| offer.regions.iter().any(|region| region == province));
        if requirements["destination"] != input.destination
            || !meets_requirements
            || !(approved_capability || input.replaces_assignment_id.is_some())
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "Use the approved capability or authorize a compatible replacement for the same destination",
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
    if let Some(approved) = committed.filter(|_| approved_capability) {
        cost = json!({"currency":"CAD","partner":approved["capability"]["company"],"location":approved["capability"]["location"],
          "technology":approved["specification"]["technology"],"material":approved["specification"]["material"],
          "color":approved["specification"]["color"],"finish":approved["specification"]["finish"],
          "total_cents":approved["total_cents"],"unit_cents":approved["terms"]["unit_cents"],"setup_cents":approved["terms"]["setup_cents"],
          "shipping_cents":approved["terms"]["shipping_cents"],"completes_at":approved["terms"]["completes_at"],
          "quote_revision":approved["revision"]});
    }
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_assignments(id,request_id,offer_id,channel,destination,state,
        cost_snapshot,instruction,issued_by,share_approved_file,estimated_completion,replaces_assignment_id,reassignment_reason)
        VALUES($1,$2,$3,$8,$4,'issued',$5::jsonb,$6,$7,$9,($5::jsonb->>'completes_at')::timestamptz,$10,$11)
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
    .bind(input.replaces_assignment_id)
    .bind(&reason)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() != 1 {
        return Err(CONFLICT);
    }
    add_event(&mut tx, input.key, "issued", &instruction, actor).await?;
    if let Some(previous) = input.replaces_assignment_id {
        sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'manufacturing.assignment.replaced',
            jsonb_build_object('assignment',$2::uuid,'replaces',$3::uuid,'reason',$4::text))")
            .bind(actor).bind(input.key).bind(previous).bind(reason).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(delivery::private(json!({"id":input.key})))
}

async fn advance(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(assignment): Path<Uuid>,
    Json(input): Json<workflow::Progress>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, ASSIGN).await?;
    let mut tx = db.begin().await?;
    workflow::record(&mut tx, assignment, actor, None, input).await?;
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

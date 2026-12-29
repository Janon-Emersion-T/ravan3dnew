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
    quantity: Option<i32>,
    cost_approval_id: Option<Uuid>,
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
    quantity: i32,
    cost_approval_id: Option<Uuid>,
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
    studio_version_id: Option<Uuid>,
    service_id: Option<Uuid>,
    quoted_approval: Option<Uuid>,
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
    additional_colors: Vec<String>,
    max_colors: i32,
    tolerance_microns: Option<i32>,
    minimum_feature_microns: Option<i32>,
    width_mm: i32,
    depth_mm: i32,
    height_mm: i32,
    unit_cents: i64,
    setup_cents: i64,
    shipping_cents: i64,
    turnaround_days: i32,
    payment_terms_days: i32,
}

#[derive(Deserialize)]
struct QueueFilter {
    stage: Option<String>,
    origin: Option<String>,
    page: Option<i32>,
}

async fn queue(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Query(filter): axum::extract::Query<QueueFilter>,
) -> Result<Response> {
    staff::permission(&db, &h, ASSIGN).await?;
    let stage = filter.stage.as_deref().unwrap_or("open");
    let origin = filter.origin.as_deref().unwrap_or("all");
    let page = filter.page.unwrap_or(1);
    if !(1..=100).contains(&page)
        || !matches!(
            stage,
            "open"
                | "all"
                | "allocation"
                | "production"
                | "ready"
                | "transit"
                | "reconciliation"
                | "held"
                | "complete"
        )
        || !matches!(
            origin,
            "all" | "catalog" | "catalog_customized" | "studio_model"
        )
    {
        return Err(bad());
    }
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(q ORDER BY estimated_completion NULLS LAST,order_created,order_id,line_id),'[]')::text
         FROM (SELECT * FROM manufacturing_staff_queue
         WHERE ($1='all' OR ($1='open' AND stage<>'complete') OR stage=$1)
           AND ($2='all' OR ($2='catalog' AND origin IN ('catalog_product','catalog_variant')) OR origin=$2)
         ORDER BY estimated_completion NULLS LAST,order_created,order_id,line_id LIMIT 26 OFFSET $3) q",
    ).bind(stage).bind(origin).bind((page-1)*25).fetch_one(&db).await?;
    let mut rows: Vec<Value> = serde_json::from_str(&raw).map_err(|_| bad())?;
    let has_more = rows.len() > 25 && page < 100;
    rows.truncate(25);
    Ok(delivery::private(
        serde_json::json!({"items":rows,"page":page,"has_more":has_more}),
    ))
}

async fn lines(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(order): Path<Uuid>,
) -> Result<Response> {
    let actor = staff::permission(&db, &h, ASSIGN).await?;
    let can_manage_finance = staff::permission(&db, &h, "manufacturing.finance.manage").await.is_ok();
    let data:String=sqlx::query_scalar("SELECT jsonb_build_object('status',o.status,
        'held',EXISTS(SELECT 1 FROM commerce_fulfillment_holds WHERE order_id=o.id),
        'items',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'quantity',coalesce((l.specification->>'manufacturing_quantity')::integer,l.quantity),
         'name',coalesce(l.specification->>'name',l.origin),
         'committed_quantity',coalesce(progress.committed_quantity,0),
         'allocated_quantity',coalesce(progress.allocated_quantity,0),
         'manufactured_quantity',coalesce(progress.manufactured_quantity,0),
         'completed_quantity',coalesce(progress.completed_quantity,0),
         'shipped_quantity',coalesce(progress.shipped_quantity,0),
         'delivered_quantity',coalesce(progress.delivered_quantity,0),
         'cost_approvals',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',approved.request_id,
             'offer_id',invitation.offer_id,'quantity',(request.specification->>'quantity')::int,
             'partner',approved.snapshot#>>'{capability,company}','destination',request.specification->>'destination',
             'total_cents',approved.total_cents) ORDER BY approved.approved_at DESC),'[]')
             FROM manufacturing_approved_quotes approved
             JOIN manufacturing_quote_requests request ON request.id=approved.request_id
             JOIN manufacturing_quote_invitations invitation ON invitation.id=approved.invitation_id
             JOIN manufacturing_quote_responses response ON response.id=approved.response_id
             JOIN commerce_quote_purchases purchase ON purchase.id=l.quote_purchase_id
             JOIN studio_quotes customer_quote ON customer_quote.id=purchase.studio_quote_id
             WHERE request.service_id=customer_quote.request_id AND request.version_id=l.studio_version_id
               AND response.expires_at>now()),
         'assignments',
            (SELECT coalesce(jsonb_agg(jsonb_build_object('id',a.id,'state',a.state,'channel',a.channel,'cost',a.cost_snapshot,
                'destination',a.destination,'quantity',a.quantity,'production_started',a.production_started,
                'measurement_comparison',jsonb_build_object(
                    'estimated_unit_weight_g',quote.snapshot#>'{manufacturing_estimate,estimated_weight_g}',
                    'estimated_unit_print_seconds',quote.snapshot#>'{manufacturing_estimate,print_seconds}',
                    'weight_basis',quote.snapshot#>'{manufacturing_estimate,weight_source}',
                    'duration_basis',quote.snapshot#>'{manufacturing_estimate,source}',
                    'estimated_batch_cost_cents',CASE WHEN $3::boolean
                        THEN quote.snapshot#>'{manufacturing_estimate,production_cost_cents}' END,
                    'estimated_batch_quantity',CASE WHEN $3::boolean THEN quote.snapshot->'quantity' END,
                    'approved_assignment_cost_cents',CASE WHEN $3::boolean THEN (
                        SELECT sum(i.total_cents-i.credits_cents)
                        FROM manufacturing_invoice_balances i WHERE i.assignment_id=a.id AND i.state='approved'
                    ) END,
                    'staff_measurement',(SELECT jsonb_build_object('inspection',i.id,'cycle',i.inspection_cycle,
                        'weight_g',i.weight_g,'sample_quantity',i.sample_quantity,'production_seconds',i.production_seconds,
                        'recorded_at',i.created_at)
                     FROM (SELECT * FROM manufacturing_inspections current_report WHERE current_report.assignment_id=a.id
                         AND current_report.source='staff' AND current_report.inspection_cycle=a.inspection_cycle
                         ORDER BY current_report.created_at DESC,current_report.id LIMIT 1) i
                     WHERE i.decision='pass' AND (i.weight_g IS NOT NULL OR i.production_seconds IS NOT NULL))),
                'can_confirm_unproduced',a.production_started AND NOT a.allocation_released
                    AND a.state IN ('printing','post_processing','quality_check','rework','packaging','cancelled')
                    AND NOT EXISTS(SELECT 1 FROM manufacturing_assignment_events e WHERE e.assignment_id=a.id AND e.state='ready')
                    AND NOT EXISTS(SELECT 1 FROM manufacturing_inspections i WHERE i.assignment_id=a.id AND i.decision='pass'),
                'can_replace',a.state IN ('cancelled','rejected') AND (NOT a.production_started OR a.allocation_released)
                    AND NOT EXISTS(SELECT 1 FROM manufacturing_assignments replacement WHERE replacement.replaces_assignment_id=a.id),
                'replaces_assignment_id',a.replaces_assignment_id,
                'unread_messages',(SELECT count(*) FROM manufacturing_assignment_messages m WHERE m.assignment_id=a.id
                    AND m.side='partner' AND m.sequence>coalesce((SELECT through FROM manufacturing_message_reads rr
                    WHERE rr.assignment_id=a.id AND rr.user_id=$2),0)),
                'reassignment_reason',a.reassignment_reason,'estimated_completion',a.estimated_completion,'revision',a.progress_revision,
                'next',CASE WHEN a.state='ready' AND EXISTS(SELECT 1 FROM manufacturing_shipments s WHERE s.assignment_id=a.id)
                    THEN ARRAY[]::text[] ELSE manufacturing_available_stages(a.state,false) END,'events',
                (SELECT coalesce(jsonb_agg(jsonb_build_object('state',e.state,'note',e.note,'at',e.recorded_at,'estimated_completion',e.estimated_completion)
                    ORDER BY e.id),'[]') FROM manufacturing_assignment_events e WHERE e.assignment_id=a.id))
             ORDER BY a.issued_at DESC),'[]')
             FROM manufacturing_requests r JOIN manufacturing_assignments a ON a.request_id=r.id
             LEFT JOIN commerce_quote_purchases purchase ON purchase.id=l.quote_purchase_id
             LEFT JOIN studio_quotes quote ON quote.id=purchase.studio_quote_id
             WHERE r.order_line_id=l.id))
         ORDER BY l.id),'[]') FROM commerce_order_lines l
         LEFT JOIN manufacturing_line_progress progress ON progress.order_line_id=l.id WHERE l.order_id=o.id
         AND (l.origin IN ('catalog_customized','studio_model') OR (l.origin IN ('catalog_product','catalog_variant') AND l.specification->>'made_to_order'='true')))
        )::text FROM commerce_orders o WHERE o.id=$1").bind(order).bind(actor).bind(can_manage_finance).fetch_optional(&db).await?.ok_or(MISSING)?;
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
        mp.snapshot->>'partner_quote' AS approved_cost,l.studio_version_id,sq.request_id AS service_id,
        mp.approval_id AS quoted_approval
        FROM commerce_order_lines l JOIN commerce_orders o ON o.id=l.order_id
        LEFT JOIN commerce_quote_purchases purchase ON purchase.id=l.quote_purchase_id
        LEFT JOIN studio_quotes sq ON sq.id=purchase.studio_quote_id
        LEFT JOIN studio_manufacturing_prices mp ON mp.quote_id=purchase.studio_quote_id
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
    let managed = spec.get("manufacturing_options");
    let matches_capability = [
        ("technology", offer.technology.as_str()),
        ("material", offer.material.as_str()),
        ("finish", offer.finish.as_str()),
    ]
    .into_iter()
    .all(|(key, configured)| {
        let expected = match (managed, key) {
            (Some(options), "finish") => options["finish"]["label"].as_str(),
            (Some(options), _) => options[key].as_str(),
            (None, _) => spec[key].as_str(),
        };
        expected.is_none_or(|value| {
            value.trim().is_empty() || value.trim().eq_ignore_ascii_case(configured)
        })
    });
    let available = std::iter::once(&offer.color)
        .chain(&offer.additional_colors)
        .collect::<Vec<_>>();
    let colors = if let Some(options) = managed {
        let Some(palette) = options["colors"].as_array() else {
            return false;
        };
        let Some(labels) = palette
            .iter()
            .map(|c| c["label"].as_str())
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        labels
    } else {
        spec["additional_colors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(
                spec["color"]
                    .as_str()
                    .filter(|value| !value.trim().is_empty()),
            )
            .collect()
    };
    let matches_palette = colors.len() <= offer.max_colors as usize
        && colors.iter().all(|required| {
            available
                .iter()
                .any(|value| value.eq_ignore_ascii_case(required.trim()))
        });
    let matches_features = [
        ("tolerance_microns", offer.tolerance_microns),
        ("minimum_feature_microns", offer.minimum_feature_microns),
    ]
    .into_iter()
    .all(|(key, capability)| {
        spec[key].as_i64().is_none_or(|required| {
            capability.is_some_and(|available| i64::from(available) <= required)
        })
    });
    matches_capability
        && matches_palette
        && matches_features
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

fn matches_quote(spec: &Value, offer: &OfferSnapshot) -> bool {
    fits(spec, offer)
        && spec["province"]
            .as_str()
            .is_some_and(|province| offer.regions.iter().any(|region| region == province))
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
    let approval_id = input
        .cost_approval_id
        .or(if work.quoted_offer == Some(input.offer_id) {
            work.quoted_approval
        } else {
            None
        });
    let previous: Option<ExistingIssue> = sqlx::query_as(
        "SELECT r.order_line_id,a.offer_id,a.destination,a.instruction,a.channel,a.share_approved_file,
            a.quantity,a.cost_approval_id,
            a.replaces_assignment_id,a.reassignment_reason
        FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id WHERE a.id=$1",
    )
    .bind(input.key).fetch_optional(&mut *tx).await?;
    if let Some(previous) = previous {
        if previous.order_line_id != line
            || previous.offer_id != input.offer_id
            || previous.cost_approval_id != approval_id
            || previous.quantity
                != input
                    .quantity
                    .unwrap_or(if input.replaces_assignment_id.is_some() {
                        previous.quantity
                    } else {
                        work.quantity
                    })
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
    let replacement_quantity = if let Some(prior) = input.replaces_assignment_id {
        let quantity: i32 = sqlx::query_scalar(
            "SELECT a.quantity FROM manufacturing_assignments a
                JOIN manufacturing_requests r ON r.id=a.request_id
                WHERE a.id=$1 AND r.order_line_id=$2 AND a.state IN ('rejected','cancelled')
                AND (NOT a.production_started OR a.allocation_released)
                AND NOT EXISTS(SELECT 1 FROM manufacturing_shipments s WHERE s.assignment_id=a.id)
                AND NOT EXISTS(SELECT 1 FROM manufacturing_assignments successor WHERE successor.replaces_assignment_id=a.id)",
        )
        .bind(prior).bind(line).fetch_optional(&mut *tx).await?.ok_or(CONFLICT)?;
        Some(quantity)
    } else {
        None
    };
    let quantity = input
        .quantity
        .or(replacement_quantity)
        .unwrap_or(work.quantity);
    if !(1..=work.quantity).contains(&quantity)
        || replacement_quantity.is_some_and(|prior| prior != quantity)
    {
        return Err(CONFLICT);
    }
    let committed_quantity: Option<i64> = sqlx::query_scalar(
        "SELECT committed_quantity FROM manufacturing_line_progress WHERE order_line_id=$1",
    )
    .bind(line)
    .fetch_optional(&mut *tx)
    .await?;
    if committed_quantity.unwrap_or(0) + i64::from(quantity) > i64::from(work.quantity) {
        return Err(Error(
            StatusCode::CONFLICT,
            "The remaining order quantity is too small for this allocation",
        ));
    }
    let offer:OfferSnapshot=sqlx::query_as("SELECT p.company AS partner,p.payment_terms_days,l.label AS location,l.regions::text[] AS regions,o.technology,o.material,o.finish,o.color,
        o.additional_colors,o.max_colors,o.tolerance_microns,o.minimum_feature_microns,
        o.width_mm,o.depth_mm,o.height_mm,o.unit_cents,o.setup_cents,o.shipping_cents,o.turnaround_days
        FROM manufacturing_partner_offers o JOIN manufacturing_partners p ON p.id=o.partner_id
        JOIN manufacturing_partner_locations l ON l.id=o.location_id
        WHERE o.id=$1 AND o.enabled AND p.enabled AND l.enabled AND o.min_quantity<=$2
        AND ($6='manual' OR EXISTS(SELECT 1 FROM manufacturing_partner_accounts a WHERE a.partner_id=p.id AND a.enabled))
        AND CASE $3 WHEN 'direct' THEN l.ships_direct AND $4='shipping' AND $5::text=ANY(l.regions::text[])
            WHEN 'collection' THEN l.allows_collection AND $4='collection' ELSE l.ships_to_ravan END
        FOR SHARE OF o,p,l")
        .bind(input.offer_id).bind(quantity).bind(&input.destination)
        .bind(&work.delivery_method).bind(&work.province).bind(channel).fetch_optional(&mut *tx).await?.ok_or(CONFLICT)?;
    let spec: Value = delivery::decode(&work.specification)?;
    let committed = work
        .approved_cost
        .as_deref()
        .map(delivery::decode)
        .transpose()?;
    let approved: Option<Value> = match approval_id {
        Some(id) if Some(id) == work.quoted_approval => {
            if quantity != work.quantity || work.quoted_offer != Some(input.offer_id) {
                return Err(CONFLICT);
            }
            committed.clone()
        }
        Some(id) => {
            let snapshot: String = sqlx::query_scalar(
                "SELECT a.snapshot::text FROM manufacturing_approved_quotes a
                 JOIN manufacturing_quote_requests r ON r.id=a.request_id
                 JOIN manufacturing_quote_invitations i ON i.id=a.invitation_id
                 JOIN manufacturing_quote_responses q ON q.id=a.response_id
                 WHERE a.request_id=$1 AND r.service_id=$2 AND r.version_id=$3 AND i.offer_id=$4
                   AND (r.specification->>'quantity')::integer=$5 AND q.expires_at>now()",
            )
            .bind(id)
            .bind(work.service_id)
            .bind(work.studio_version_id)
            .bind(input.offer_id)
            .bind(quantity)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(CONFLICT)?;
            Some(delivery::decode(&snapshot)?)
        }
        None => None,
    };
    if let Some(frozen) = committed.as_ref() {
        let requirements = &frozen["specification"];
        if requirements["destination"] != input.destination
            || !(approved.is_some() || input.replaces_assignment_id.is_some())
            || !matches_quote(requirements, &offer)
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "Use an approved quote for this quantity and destination or authorize a compatible replacement",
            ));
        }
        if let Some(current) = approved.as_ref() {
            let mut original = requirements.clone();
            let mut proposed = current["specification"].clone();
            original.as_object_mut().ok_or(CONFLICT)?.remove("quantity");
            proposed.as_object_mut().ok_or(CONFLICT)?.remove("quantity");
            if original != proposed {
                return Err(CONFLICT);
            }
        }
    } else if !fits(&spec, &offer) {
        return Err(CONFLICT);
    }
    if let Some(approval) = approved.as_ref()
        && (approval["specification"]["destination"] != input.destination
            || !matches_quote(&approval["specification"], &offer))
    {
        return Err(CONFLICT);
    }
    let request:Uuid=sqlx::query_scalar("INSERT INTO manufacturing_requests(id,order_line_id,order_id,quantity,specification,created_by)
        VALUES($1,$2,$3,$4,$5::jsonb,$6) ON CONFLICT(order_line_id) DO UPDATE SET order_line_id=excluded.order_line_id RETURNING id")
        .bind(Uuid::new_v4()).bind(line).bind(work.order_id).bind(work.quantity).bind(&work.specification).bind(actor)
        .fetch_one(&mut *tx).await?;
    let mut cost = json!({"currency":"CAD","partner":offer.partner,"location":offer.location,"technology":offer.technology,
        "material":offer.material,"color":offer.color,"finish":offer.finish,"unit_cents":offer.unit_cents,
        "setup_cents":offer.setup_cents,"shipping_cents":offer.shipping_cents,"turnaround_days":offer.turnaround_days,
        "total_cents":offer.unit_cents*i64::from(quantity)+offer.setup_cents+offer.shipping_cents});
    if let Some(approved) = approved {
        cost = json!({"currency":"CAD","partner":approved["capability"]["company"],"location":approved["capability"]["location"],
          "technology":approved["specification"]["technology"],"material":approved["specification"]["material"],
          "color":approved["specification"]["color"],"finish":approved["specification"]["finish"],
          "total_cents":approved["total_cents"],"unit_cents":approved["terms"]["unit_cents"],"setup_cents":approved["terms"]["setup_cents"],
          "shipping_cents":approved["terms"]["shipping_cents"],"completes_at":approved["terms"]["completes_at"],
          "quote_revision":approved["revision"]});
    }
    cost["capability_limits"] = json!({"primary_color":offer.color,"additional_colors":offer.additional_colors,
        "max_colors":offer.max_colors,"tolerance_microns":offer.tolerance_microns,"minimum_feature_microns":offer.minimum_feature_microns});
    cost["payment_terms_days"] = json!(offer.payment_terms_days);
    let inserted = sqlx::query(
        "INSERT INTO manufacturing_assignments(id,request_id,offer_id,channel,destination,state,
        cost_snapshot,instruction,issued_by,share_approved_file,estimated_completion,replaces_assignment_id,reassignment_reason,quantity,cost_approval_id)
        VALUES($1,$2,$3,$8,$4,'issued',$5::jsonb,$6,$7,$9,($5::jsonb->>'completes_at')::timestamptz,$10,$11,$12,$13)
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
    .bind(quantity)
    .bind(approval_id)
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
    if input.confirm_unproduced {
        staff::permission(&db, &h, REASSIGN).await?;
    }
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
    add_event_with_estimate(tx, id, state, note, actor, None).await
}

pub(super) async fn add_event_with_estimate(
    tx: &mut Tx<'_>,
    id: Uuid,
    state: &str,
    note: &str,
    actor: Uuid,
    estimate: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<()> {
    let (event,order,destination):(i64,Uuid,String)=sqlx::query_as(
        "WITH added AS (
            INSERT INTO manufacturing_assignment_events(assignment_id,state,note,actor,estimated_completion)
            VALUES($1,$2,$3,$4,$5) RETURNING id,assignment_id
         )
         SELECT e.id,r.order_id,a.destination FROM added e JOIN manufacturing_assignments a ON a.id=e.assignment_id
         JOIN manufacturing_requests r ON r.id=a.request_id",
    )
    .bind(id).bind(state).bind(note).bind(actor).bind(estimate).fetch_one(&mut **tx).await?;
    if state == "issued" {
        notifications::for_partner(
            tx,
            id,
            "partner_assignment",
            format!("partner_assignment:{id}"),
            "issued",
        )
        .await?;
    }
    let public_state = match (state, destination.as_str()) {
        ("issued", _) => "awaiting partner acceptance".into(),
        ("cancelled" | "rejected", _) => "under staff review".into(),
        ("dispatched", "ravan") => "in transit to Ravan3D".into(),
        ("delivered", "ravan") => "received by Ravan3D".into(),
        _ => state.replace('_', " "),
    };
    notifications::for_order(
        tx,
        order,
        "production_updated",
        format!("production_updated:{event}"),
        &public_state,
    )
    .await?;
    Ok(())
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/manufacturing/offers", get(options))
        .route("/api/admin/manufacturing/queue", get(queue))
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

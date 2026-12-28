use super::*;

#[derive(Deserialize)]
struct Create {
    version: Uuid,
    specification: Specification,
    offers: Vec<Uuid>,
    share_model: bool,
    validity_days: i32,
}
#[derive(Deserialize)]
struct Approval {
    response: Uuid,
    override_reason: Option<String>,
}

const CANDIDATES: &str = "SELECT to_jsonb(t)::text FROM (SELECT o.id,o.partner_id,p.company,l.label AS location,p.priority,
    o.technology,o.material,o.color,o.finish,o.additional_colors,o.max_colors,o.tolerance_microns,o.minimum_feature_microns,o.width_mm,o.depth_mm,o.height_mm,l.regions,
    o.unit_cents,o.setup_cents,o.shipping_cents,o.turnaround_days,o.restrictions,
    (o.unit_cents*$8+o.setup_cents+o.shipping_cents) AS expected_cents
    FROM manufacturing_partner_offers o JOIN manufacturing_partners p ON p.id=o.partner_id
    JOIN manufacturing_partner_locations l ON l.id=o.location_id
    WHERE p.enabled AND o.enabled AND l.enabled AND lower(o.technology)=lower($1) AND lower(o.material)=lower($2)
      AND manufacturing_palette_matches(o.color,o.additional_colors,o.max_colors,$3)
      AND ($4='' OR lower(o.finish)=lower($4))
      AND ($12::int IS NULL OR o.tolerance_microns<=$12)
      AND ($13::int IS NULL OR o.minimum_feature_microns<=$13)
      AND o.width_mm >= $5 AND o.depth_mm >= $6 AND o.height_mm >= $7 AND o.min_quantity <= $8
      AND $9::text=ANY(l.regions::text[])
      AND CASE $10 WHEN 'direct' THEN l.ships_direct WHEN 'collection' THEN l.allows_collection ELSE l.ships_to_ravan END
      AND EXISTS(SELECT 1 FROM manufacturing_partner_accounts a WHERE a.partner_id=p.id AND a.enabled)
      AND ($11::uuid[] IS NULL OR o.id=ANY($11))
    ORDER BY p.priority DESC,expected_cents,p.company,o.id LIMIT 100 FOR SHARE OF o,p,l) t";

pub(super) async fn matched(
    tx: &mut Tx<'_>,
    spec: &Specification,
    ids: Option<&[Uuid]>,
) -> Result<Vec<Value>> {
    sqlx::query_scalar::<_, String>(CANDIDATES)
        .bind(&spec.technology)
        .bind(&spec.material)
        .bind(spec.palette())
        .bind(&spec.finish)
        .bind(spec.width_mm)
        .bind(spec.depth_mm)
        .bind(spec.height_mm)
        .bind(i64::from(spec.quantity))
        .bind(&spec.province)
        .bind(&spec.destination)
        .bind(ids)
        .bind(spec.tolerance_microns)
        .bind(spec.minimum_feature_microns)
        .fetch_all(&mut **tx)
        .await?
        .iter()
        .map(|row| delivery::decode(row))
        .collect()
}

async fn candidates(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(spec): Json<Specification>,
) -> Result<Response> {
    origin(&h)?;
    super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    let result = matched(&mut tx, &spec.validate()?, None).await?;
    Ok(delivery::private(json!(result)))
}

async fn create(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(service): Path<Uuid>,
    Json(input): Json<Create>,
) -> Result<Response> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let spec = input.specification.validate()?;
    if !(1..=60).contains(&input.validity_days) || !(1..=20).contains(&input.offers.len()) {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let service_row:Option<(String,Option<Uuid>)>=sqlx::query_as("SELECT r.specification::text,r.version_id FROM studio_service_requests r
        JOIN studio_projects p ON p.id=r.project_id JOIN studio_versions v ON v.project_id=p.id
        WHERE r.id=$1 AND r.kind='manufacturing' AND r.state IN ('requested','assigned','changes','quoted')
          AND p.state<>'deleted' AND v.id=$2
          AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
          AND (NOT $3 OR EXISTS (SELECT 1 FROM studio_files f WHERE f.id=v.file_id AND f.project_id=p.id
            AND f.mime='model/gltf-binary' AND f.kind IN ('uploaded','generated','design')))
        FOR UPDATE OF r,p").bind(service).bind(input.version).bind(input.share_model)
        .fetch_optional(&mut *tx).await?;
    let (saved, requested_version) = service_row.ok_or(MISSING)?;
    let saved = delivery::decode(&saved)?;
    if let Some(options) = saved.get("manufacturing_options") {
        let colors = options["colors"].as_array().ok_or_else(bad)?;
        let expected = colors
            .iter()
            .map(|color| {
                color["label"]
                    .as_str()
                    .ok_or_else(bad)
                    .map(str::to_lowercase)
            })
            .collect::<Result<std::collections::HashSet<_>>>()?;
        if expected != spec.palette().into_iter().collect()
            || requested_version != Some(input.version)
            || ![
                (options["technology"].as_str(), spec.technology.as_str()),
                (options["material"].as_str(), spec.material.as_str()),
                (options["finish"]["label"].as_str(), spec.finish.as_str()),
            ]
            .into_iter()
            .all(|(saved, selected)| {
                saved.is_some_and(|value| value.eq_ignore_ascii_case(selected))
            })
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "Use the saved model, material, finish and full color selection",
            ));
        }
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM manufacturing_quote_requests
        WHERE service_id=$1 AND state='open' AND expires_at>now())",
    )
    .bind(service)
    .fetch_one(&mut *tx)
    .await?;
    if open {
        return Err(Error(
            StatusCode::CONFLICT,
            "Close the existing open quotation request first",
        ));
    }
    let choices = matched(&mut tx, &spec, Some(&input.offers)).await?;
    if choices.len() != input.offers.len() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Every selected printing capability must still qualify",
        ));
    }
    let mut partners = std::collections::HashSet::new();
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO manufacturing_quote_requests(id,service_id,version_id,specification,share_model,expires_at,actor)
        VALUES($1,$2,$3,$4::jsonb,$5,now()+make_interval(days=>$6),$7)")
        .bind(id).bind(service).bind(input.version).bind(json!(spec).to_string()).bind(input.share_model)
        .bind(input.validity_days).bind(actor).execute(&mut *tx).await?;
    for choice in choices {
        let supplier: Uuid =
            serde_json::from_value(choice["partner_id"].clone()).map_err(|_| bad())?;
        let offer: Uuid = serde_json::from_value(choice["id"].clone()).map_err(|_| bad())?;
        if !partners.insert(supplier) {
            return Err(Error(
                StatusCode::CONFLICT,
                "Choose one capability for each invited partner",
            ));
        }
        sqlx::query("INSERT INTO manufacturing_quote_invitations(request_id,partner_id,offer_id,capability_snapshot)
            VALUES($1,$2,$3,$4::jsonb)").bind(id).bind(supplier).bind(offer).bind(choice.to_string()).execute(&mut *tx).await?;
    }
    audit(&mut tx, actor, id, "quotation_request", service).await?;
    tx.commit().await?;
    Ok(delivery::private(json!({"id":id})))
}

async fn list(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(service): Path<Uuid>,
) -> Result<Response> {
    super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(v ORDER BY created_at DESC,id),'[]')::text FROM (
        SELECT r.id,r.version_id,r.specification,r.share_model,r.expires_at,r.created_at,
          CASE WHEN r.state='open' AND r.expires_at<=now() THEN 'expired' ELSE r.state END AS state,
          (SELECT jsonb_build_object('id',a.response_id,'total_cents',a.total_cents,'snapshot',a.snapshot)
            FROM manufacturing_approved_quotes a WHERE a.request_id=r.id) AS approval,
          (SELECT jsonb_build_object('at',s.created_at,'response',s.response_id,'ranking',s.snapshot->'ranking')
            FROM manufacturing_selection_recommendations s WHERE s.request_id=r.id ORDER BY s.id DESC LIMIT 1) AS recommendation,
          (SELECT jsonb_agg(jsonb_build_object('id',i.id,'partner',i.capability_snapshot->>'company',
             'offer_id',i.offer_id,'declined',i.declined_at IS NOT NULL,
             'quotes',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',q.id,'revision',q.revision,'terms',q.terms,
                  'total_cents',q.total_cents,'expires_at',q.expires_at,'expired',q.expires_at<=now(),'rejected',q.rejected_at IS NOT NULL) ORDER BY q.revision DESC),'[]')
                  FROM manufacturing_quote_responses q WHERE q.invitation_id=i.id),
             'messages',(SELECT coalesce(jsonb_agg(jsonb_build_object('side',m.side,'body',m.body,'created_at',m.created_at)
                  ORDER BY m.id),'[]') FROM manufacturing_quote_messages m WHERE m.invitation_id=i.id)
            ) ORDER BY i.id) FROM manufacturing_quote_invitations i WHERE i.request_id=r.id) AS invitations
        FROM manufacturing_quote_requests r WHERE r.service_id=$1 ORDER BY r.created_at DESC LIMIT 20
        ) v").bind(service).fetch_one(&db).await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn approve(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Approval>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let reason = input
        .override_reason
        .as_deref()
        .map(|reason| note_text(reason, 1000, true))
        .transpose()?
        .filter(|reason| !reason.is_empty());
    if reason.is_some() {
        super::super::staff::permission(&db, &h, selection::OVERRIDE).await?;
    }
    let mut tx = db.begin().await?;
    let invite = invitation(&mut tx, id, None).await?;
    let approved: Option<Uuid> = sqlx::query_scalar(
        "SELECT response_id FROM manufacturing_approved_quotes WHERE request_id=$1 AND invitation_id=$2",
    )
    .bind(invite.request_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if approved == Some(input.response) {
        return Ok(StatusCode::NO_CONTENT);
    }
    invite.require_open()?;
    let policy = selection::policy(&mut tx).await?;
    let rank = selection::ranked(&mut tx, invite.request_id, &policy).await?;
    let chosen = rank
        .iter()
        .position(|row| row.response == input.response)
        .ok_or(CLOSED)?;
    if policy.mode != "manual" && chosen != 0 && reason.is_none() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Choose the recommended quotation or record an authorized override reason",
        ));
    }
    let evidence = json!({"mode":policy.mode,"policy_revision":policy.revision,"rank":chosen+1,
        "recommended":rank.first().map(|row|row.response),"override_reason":reason});
    let inserted=sqlx::query("INSERT INTO manufacturing_approved_quotes(request_id,invitation_id,response_id,actor,total_cents,snapshot)
        SELECT r.id,i.id,q.id,$4,q.total_cents,jsonb_build_object('currency','CAD','terms',q.terms,'total_cents',q.total_cents,
            'capability',i.capability_snapshot||jsonb_build_object('technology',o.technology,'material',o.material,
                'color',o.color,'finish',o.finish,'additional_colors',o.additional_colors,'max_colors',o.max_colors,
                'tolerance_microns',o.tolerance_microns,'minimum_feature_microns',o.minimum_feature_microns,
                'width_mm',o.width_mm,'depth_mm',o.depth_mm,'height_mm',o.height_mm),
            'specification',r.specification,'version',r.version_id,
            'partner_id',i.partner_id,'expires_at',q.expires_at,'revision',q.revision,'selection',$5::jsonb)
        FROM manufacturing_quote_responses q JOIN manufacturing_quote_invitations i ON i.id=q.invitation_id
        JOIN manufacturing_partner_offers o ON o.id=i.offer_id
        JOIN manufacturing_quote_requests r ON r.id=i.request_id JOIN studio_versions v ON v.id=r.version_id
        JOIN studio_projects p ON p.id=v.project_id
        WHERE q.id=$1 AND r.id=$2 AND i.id=$3 AND q.expires_at>now() AND q.rejected_at IS NULL AND p.state<>'deleted'
        AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
        AND q.revision=(SELECT max(x.revision) FROM manufacturing_quote_responses x WHERE x.invitation_id=i.id)")
        .bind(input.response).bind(invite.request_id).bind(id).bind(actor).bind(evidence.to_string()).execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(CLOSED);
    }
    sqlx::query("UPDATE manufacturing_quote_requests SET state='approved' WHERE id=$1")
        .bind(invite.request_id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        actor,
        invite.request_id,
        "quotation_approved",
        input.response,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    let changed = sqlx::query(
        "UPDATE manufacturing_quote_requests SET state='cancelled' WHERE id=$1 AND state='open'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(CLOSED);
    }
    audit(&mut tx, actor, id, "quotation_cancelled", id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn message(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Message>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    invitation(&mut tx, id, None).await?.require_open()?;
    add_message(&mut tx, id, actor, "staff", input).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reject(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((invite, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = super::super::staff::permission(&db, &h, MANAGE_QUOTES).await?;
    let mut tx = db.begin().await?;
    let request = invitation(&mut tx, invite, None).await?;
    request.require_open()?;
    let result = sqlx::query(
        "UPDATE manufacturing_quote_responses SET rejected_at=coalesce(rejected_at,now())
        WHERE id=$1 AND invitation_id=$2",
    )
    .bind(id)
    .bind(invite)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() != 1 {
        return Err(MISSING);
    }
    audit(&mut tx, actor, request.request_id, "quotation_rejected", id).await?;
    selection::refresh_automatic(&mut tx, request.request_id, actor).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/manufacturing/quote-candidates",
            post(candidates),
        )
        .route(
            "/api/admin/manufacturing/services/{service}/quotes",
            get(list).post(create),
        )
        .route("/api/admin/manufacturing/quotes/{id}/cancel", post(cancel))
        .route(
            "/api/admin/manufacturing/invitations/{id}/approve",
            post(approve),
        )
        .route(
            "/api/admin/manufacturing/invitations/{invite}/quotes/{id}/reject",
            post(reject),
        )
        .route(
            "/api/admin/manufacturing/invitations/{id}/messages",
            post(message),
        )
}

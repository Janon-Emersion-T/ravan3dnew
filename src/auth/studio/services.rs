use super::*;
use axum::extract::{Path, Query};

#[derive(Deserialize)]
struct Service {
    kind: String,
    source_version: Option<Uuid>,
    instructions: Option<String>,
    reference_id: Option<Uuid>,
}
async fn request(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(project): Path<Uuid>,
    Json(input): Json<Service>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !matches!(input.kind.as_str(), "professional" | "manufacturing") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let p = projects::lock(&mut tx, project, user).await?;
    if input.kind != "professional"
        && (input.source_version.is_some()
            || input.instructions.is_some()
            || input.reference_id.is_some())
    {
        return Err(bad());
    }
    let explicit_revision = input.source_version.is_some()
        || input.instructions.is_some()
        || input.reference_id.is_some();
    let mut snapshot = parse(&p.specification)?;
    if let Some(instructions) = input.instructions {
        snapshot["professional_instructions"] =
            json!(addresses::clean(&instructions, 1000, false)?);
    }
    let source = input.source_version.or(p.active_version);
    if input.kind == "manufacturing"
        && let Some(version) = source
        && let Some(options) = materials::selection(&mut tx, project, version).await?
    {
        snapshot["material"] = options["material"].clone();
        snapshot["primary_color"] = options["colors"][0]["label"].clone();
        snapshot["surface_finish"] = options["finish"]["label"].clone();
        snapshot["manufacturing_options"] = options;
    }
    if let Some(reference_id) = input.reference_id {
        let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM studio_files WHERE id=$1 AND project_id=$2 AND kind='reference')")
            .bind(reference_id).bind(project).fetch_one(&mut *tx).await?;
        if !owned {
            return Err(MISSING);
        }
        snapshot["professional_reference_id"] = json!(reference_id);
    }
    if let Some(version) = input.source_version {
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
                WHERE v.id=$1 AND v.project_id=$2 AND (f.kind='uploaded' OR EXISTS (
                    SELECT 1 FROM studio_versions shared WHERE shared.project_id=v.project_id AND shared.file_id=v.file_id
                    AND (SELECT decision FROM studio_reviews WHERE version_id=shared.id ORDER BY id DESC LIMIT 1)='approved'
                ))
            )",
        )
        .bind(version)
        .bind(project)
        .fetch_one(&mut *tx)
        .await?;
        if !owned {
            return Err(MISSING);
        }
    }
    let permitted:bool=sqlx::query_scalar(
        "SELECT enabled AND CASE WHEN $1='professional' THEN professional ELSE $2::uuid IS NOT NULL END FROM studio_settings",
    ).bind(&input.kind).bind(p.active_version).fetch_one(&mut *tx).await?;
    if !permitted {
        return Err(UNAVAILABLE);
    }
    let id = Uuid::new_v4();
    let saved:Option<Uuid>=sqlx::query_scalar(
        "INSERT INTO studio_service_requests(id,project_id,kind,version_id,specification,designer_source_version_id,included_revisions,revision_unit_cents)
         VALUES($1,$2,$3,$4,$5::jsonb,$6,
           (SELECT coalesce(c.included_revisions,p.included_revisions) FROM studio_professional_policy p
            LEFT JOIN studio_customer_revision_policies c ON c.user_id=$7 WHERE $3='professional'),
           (SELECT revision_cents FROM studio_professional_policy WHERE $3='professional'))
         ON CONFLICT(project_id,kind) WHERE state IN ('requested','assigned','quoted','changes') DO NOTHING RETURNING id",
    ).bind(id).bind(project).bind(&input.kind).bind(source).bind(encode(&snapshot)?).bind(input.source_version).bind(user).fetch_optional(&mut *tx).await?;
    let result = if let Some(id) = saved {
        if input.kind == "professional" {
            notify(
                &mut tx,
                user,
                project,
                "design_request_received",
                &format!("design-request:{id}"),
                "Your professional design request has been received.",
            )
            .await?;
        }
        id
    } else if explicit_revision {
        return Err(Error(
            StatusCode::CONFLICT,
            "This project already has an open professional design request",
        ));
    } else {
        sqlx::query_scalar(
            "SELECT id FROM studio_service_requests WHERE project_id=$1 AND kind=$2
                            AND state IN ('requested','assigned','quoted','changes')",
        )
        .bind(project)
        .bind(input.kind)
        .fetch_one(&mut *tx)
        .await?
    };
    tx.commit().await?;
    Ok(private(json!({"id":result})))
}

#[derive(Deserialize)]
struct Text {
    body: String,
}
async fn customer_message(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Text>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let body = clean(&input.body, 2400, false)?;
    let mut tx = db.begin().await?;
    projects::lock(&mut tx, id, user).await?;
    let open:bool=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM studio_service_requests WHERE project_id=$1 AND state IN ('requested','assigned','changes','quoted','accepted'))
          AND (SELECT count(*) FROM studio_messages WHERE project_id=$1 AND role='customer'
                    AND created_at>now()-interval '1 hour')<30",
    ).bind(id).fetch_one(&mut *tx).await?;
    if !open {
        return Err(CHANGED);
    }
    save_message(&mut tx, id, "customer", body).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn save_message(
    tx: &mut Tx<'_>,
    project: Uuid,
    role: &str,
    text: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO studio_messages(id,project_id,role,body) VALUES($1,$2,$3,$4)")
        .bind(Uuid::new_v4())
        .bind(project)
        .bind(role)
        .bind(text)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
struct Decision {
    decision: String,
}
async fn decide(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Decision>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !matches!(input.decision.as_str(), "accepted" | "declined" | "changes") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let request:Option<(Uuid,Uuid,String)>=sqlx::query_as(
        "SELECT r.id,p.id,r.kind FROM studio_service_requests r JOIN studio_quotes q ON q.request_id=r.id
         JOIN studio_projects p ON p.id=r.project_id
         WHERE q.id=$1 AND p.user_id=$2 AND p.state<>'deleted' AND r.state='quoted' AND q.extra_revision_units IS NULL AND q.expires_at>now()
         AND q.id=(SELECT q2.id FROM studio_quotes q2 WHERE q2.request_id=r.id AND q2.extra_revision_units IS NULL ORDER BY q2.created_at DESC LIMIT 1)
         FOR UPDATE OF r",
    ).bind(id).bind(user).fetch_optional(&mut *tx).await?;
    let (request, project, kind) = request.ok_or(CHANGED)?;
    sqlx::query("INSERT INTO studio_quote_decisions(quote_id,decision) VALUES($1,$2)")
        .bind(id)
        .bind(&input.decision)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE studio_service_requests SET state=$2 WHERE id=$1")
        .bind(request)
        .bind(&input.decision)
        .execute(&mut *tx)
        .await?;
    if kind == "manufacturing" && input.decision == "accepted" {
        notify(&mut tx,user,project,"manufacturing_quote_accepted",&format!("manufacturing-accepted:{id}"),
            "You accepted a manufacturing quotation. Open your Studio project to see the next step.").await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(sqlx::FromRow)]
pub(in crate::auth) struct Payable {
    model: Uuid,
    pub(in crate::auth) amount: i64,
    pub(in crate::auth) snapshot: String,
    partner_price: Option<String>,
    enabled: bool,
    revision: i64,
    location: String,
    instructions: String,
    tax_basis_points: i32,
    hold_hours: i32,
}
pub(in crate::auth) async fn payable(tx: &mut Tx<'_>, id: Uuid, user: Uuid) -> Result<Payable> {
    sqlx::query_as(
        "SELECT r.version_id AS model,q.amount_cents AS amount,(q.snapshot-'manufacturing_estimate')::text AS snapshot,mp.snapshot::text AS partner_price,cp.enabled,cp.revision,
           cp.location,cp.instructions,cp.tax_basis_points,cp.hold_hours
         FROM studio_quotes q JOIN studio_service_requests r ON r.id=q.request_id
         JOIN studio_projects p ON p.id=r.project_id JOIN studio_quote_decisions d ON d.quote_id=q.id
         LEFT JOIN studio_manufacturing_prices mp ON mp.quote_id=q.id
         CROSS JOIN collection_policy cp
         WHERE q.id=$1 AND p.user_id=$2 AND r.state='accepted' AND d.decision='accepted'
         AND p.state<>'deleted' AND q.expires_at>now() AND r.kind='manufacturing' AND r.version_id IS NOT NULL
         AND (SELECT decision FROM studio_reviews WHERE version_id=r.version_id ORDER BY id DESC LIMIT 1)='approved'
         FOR SHARE OF cp,r",
    ).bind(id).bind(user).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

fn order_tax(price: &Payable, subtotal: i64) -> Result<(i64, i64)> {
    if !price.enabled {
        return Err(UNAVAILABLE);
    }
    let tax = (subtotal * i64::from(price.tax_basis_points) + 5000) / 10000;
    Ok((tax, subtotal + tax))
}

#[derive(Deserialize)]
struct CollectionSelection {
    promo_code: Option<String>,
}

pub(in crate::auth) async fn collection_promotion(
    tx: &mut Tx<'_>,
    user: Uuid,
    payable: &Payable,
    code: Option<&str>,
    reserve: bool,
) -> Result<Option<promotions::Applied>> {
    let code = code.filter(|value| !value.trim().is_empty());
    let Some(code) = code else {
        return Ok(None);
    };
    let snapshot = payable.partner_price.as_deref().ok_or(Error(
        StatusCode::CONFLICT,
        "This promotion requires a partner-priced manufacturing quotation",
    ))?;
    let price = manufacturing::pricing::promotion_price(snapshot, payable.amount)?;
    promotions::review_service_price(
        tx,
        user,
        promotions::Service::Manufacturing,
        Some(code),
        price,
        reserve,
    )
    .await
}

async fn payable_preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(selection): Query<CollectionSelection>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let p = payable(&mut tx, id, user).await?;
    let promotion =
        collection_promotion(&mut tx, user, &p, selection.promo_code.as_deref(), false).await?;
    let subtotal = p.amount - promotion.as_ref().map_or(0, |promo| promo.discount_cents);
    let (tax, total) = order_tax(&p, subtotal)?;
    Ok(private(
        json!({"subtotal_cents":subtotal,"tax_cents":tax,"total_cents":total,
        "promotion":promotion,"promotion_version":promotions::version(promotion.as_ref())?,
        "revision":p.revision,"location":p.location,"instructions":p.instructions,"currency":"CAD"}),
    ))
}
#[derive(Deserialize)]
struct Confirm {
    revision: i64,
    total_cents: i64,
    promo_code: Option<String>,
    promotion_version: Option<String>,
}
async fn payable_confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    if let Some((existing,)) = sqlx::query_as::<_, (Uuid,)>(
        "SELECT order_id FROM commerce_quote_purchases WHERE user_id=$1 AND studio_quote_id=$2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    {
        return Ok(private(json!({"id":existing})));
    }
    let price = payable(&mut tx, id, user).await?;
    let promotion =
        collection_promotion(&mut tx, user, &price, input.promo_code.as_deref(), true).await?;
    let subtotal = price.amount - promotion.as_ref().map_or(0, |promo| promo.discount_cents);
    let (tax, total) = order_tax(&price, subtotal)?;
    if input.revision != price.revision
        || input.total_cents != total
        || input.promotion_version != promotions::version(promotion.as_ref())?
    {
        return Err(CHANGED);
    }
    let order = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO commerce_orders(id,user_id,checkout_key,studio_quote_id,payment_method,delivery_method,currency,
              subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at)
         VALUES($1,$2,$1,$3,'cash_on_collection','collection','CAD',$4,$5,$6,$7,$8,$9,$10,now()+make_interval(hours=>$11))",
    ).bind(order).bind(user).bind(id).bind(subtotal).bind(tax).bind(total).bind(price.revision)
        .bind(price.tax_basis_points).bind(&price.location).bind(&price.instructions).bind(price.hold_hours)
        .execute(&mut *tx).await?;
    store_line(&mut tx, order, id, &price, subtotal).await?;
    promotions::record_redemption(&mut tx, user, order, promotion.as_ref()).await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    if total == 0 {
        orders::set_status(&mut tx, order, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(private(json!({"id":order})))
}

pub(in crate::auth) async fn store_line(
    tx: &mut Tx<'_>,
    order: Uuid,
    id: Uuid,
    price: &Payable,
    subtotal: i64,
) -> Result<()> {
    let snapshot = parse(&price.snapshot)?;
    let line = json!({"name":snapshot["title"],"sku":null,"variant_name":null,"made_to_order":true,
                  "studio_quote":id,"model_version":price.model,"specification":snapshot["specification"],
                  "manufacturing_quantity":snapshot["quantity"].as_i64().unwrap_or(1)});
    let purchase: Uuid = sqlx::query_scalar(
        "INSERT INTO commerce_quote_purchases(order_id,user_id,studio_quote_id)
         SELECT id,user_id,$2 FROM commerce_orders WHERE id=$1 RETURNING commerce_quote_purchases.id",
    )
    .bind(order)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO commerce_order_lines(id,order_id,studio_version_id,origin,quantity,unit_cents,stock_reserved,specification,quote_purchase_id)
         VALUES($1,$2,$3,'studio_model',1,$4,false,$5::jsonb,$6)",
    ).bind(Uuid::new_v4()).bind(order).bind(price.model).bind(subtotal).bind(encode(&line)?).bind(purchase).execute(&mut **tx).await?;
    cart::remove_purchased(tx, order, "manufacturing", id).await?;
    Ok(())
}

async fn estimated(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path((project, version)): Path<(Uuid, Uuid)>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let p = projects::owned(&db, project, user).await?;
    let result = estimate::calculate(&db, &p, version).await?;
    let scope: String = sqlx::query_scalar("SELECT studio_customer_pricing_visibility($1)")
        .bind(user)
        .fetch_one(&db)
        .await?;
    let mut fields = json!({"total_cents":result.total_cents,"currency":"CAD","quantity":result.quantity,
         "width_mm":result.width_mm,"height_mm":result.height_mm,"depth_mm":result.depth_mm,
         "estimated_weight_g":result.estimated_weight_g,"print_minutes":result.print_minutes,
         "basis":result.source,"weight_basis":result.weight_source,"print_seconds":result.print_seconds,
         "confidence":if result.slice.is_some() {"sliced_model"} else {"planning_estimate"},
         "option_premium_cents":result.option_premium_cents});
    if scope == "detailed" {
        fields["model_volume_mm3"] = json!(result.model_volume_mm3);
        fields["model_surface_mm2"] = json!(result.model_surface_mm2);
        fields["material_consumption_g"] = json!(result.material_consumption_g);
    }
    if scope == "total" {
        fields =
            json!({"total_cents":result.total_cents,"currency":"CAD","quantity":result.quantity});
    }
    Ok(private(fields))
}

async fn notifications(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let owner = owner(&db, &h).await?;
    let rows:String=sqlx::query_scalar(
        "SELECT coalesce(json_agg(n),'[]')::text FROM (
           SELECT id,project_id,event,body,read_at,created_at FROM studio_notifications WHERE user_id=$1 AND audience='customer' AND project_id IS NOT NULL
           ORDER BY created_at DESC LIMIT 50) n",
    ).bind(owner).fetch_one(&db).await?;
    Ok(private(parse(&rows)?))
}
async fn read_notification(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let owner = owner(&db, &h).await?;
    sqlx::query("UPDATE studio_notifications SET read_at=coalesce(read_at,now()) WHERE user_id=$1 AND id=$2 AND audience='customer' AND project_id IS NOT NULL")
        .bind(owner).bind(id).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio/projects/{id}/services", post(request))
        .route("/api/studio/projects/{id}/message", post(customer_message))
        .route(
            "/api/studio/projects/{id}/versions/{version}/estimate",
            get(estimated),
        )
        .route("/api/studio/quotes/{id}/decision", post(decide))
        .route(
            "/api/studio/quotes/{id}/collection",
            get(payable_preview).post(payable_confirm),
        )
        .route("/api/studio/notifications", get(notifications))
        .route(
            "/api/studio/notifications/{id}/read",
            post(read_notification),
        )
}

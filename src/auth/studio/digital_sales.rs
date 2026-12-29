use super::*;
use axum::{
    Extension,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query},
    routing::put,
};
use serde::Serialize;
use sqlx::FromRow;

#[derive(FromRow, Serialize)]
pub(in crate::auth) struct Offer {
    title: String,
    artifact_id: Uuid,
    #[serde(skip)]
    version_id: Uuid,
    #[serde(skip)]
    price_floor_cents: i64,
    #[serde(skip)]
    membership_discount: bool,
    listing_id: Option<Uuid>,
    listing_revision: Option<i64>,
    price_cents: i64,
    license: String,
    license_terms: String,
    max_downloads: i32,
    entitlement_days: i32,
}

#[derive(Serialize)]
pub(in crate::auth) struct Quote {
    offer: Offer,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::auth) promotion: Option<promotions::Applied>,
    billing: addresses::Address,
    pub(in crate::auth) tax_basis_points: i32,
    pub(in crate::auth) tax_cents: i64,
    pub(in crate::auth) total_cents: i64,
    instructions: String,
    hold_hours: i32,
}

#[derive(Deserialize)]
pub(in crate::auth) struct Choose {
    pub(in crate::auth) billing: Uuid,
    pub(in crate::auth) promo_code: Option<String>,
}

#[derive(Deserialize)]
struct Confirm {
    key: Uuid,
    #[serde(flatten)]
    choice: Choose,
    quote_version: String,
}

pub(in crate::auth) async fn eligible_offer(
    tx: &mut Tx<'_>,
    user: Uuid,
    id: Uuid,
    public: bool,
) -> Result<Offer> {
    sqlx::query_as("SELECT coalesce(l.title,p.title) AS title,d.artifact_id,d.price_cents,d.license,d.license_terms,d.max_downloads,d.entitlement_days,
        v.id AS version_id,d.price_floor_cents,d.membership_discount,l.id AS listing_id,l.revision AS listing_revision
        FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
        JOIN studio_digital_policies d ON d.version_id=v.id
        LEFT JOIN studio_public_digital_catalog l ON l.version_id=v.id AND $3
        WHERE (CASE WHEN $3::boolean THEN l.id=$1 ELSE v.id=$1 AND p.user_id=$2 END) AND p.state<>'deleted' AND d.enabled AND d.artifact_id IS NOT NULL AND btrim(d.license_terms)<>''
          AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
        AND (NOT EXISTS (SELECT 1 FROM studio_completed_design_versions completed WHERE completed.version_id=v.id)
               OR (NOT $3 AND EXISTS(SELECT 1 FROM studio_professional_digital_conversions c
                         WHERE c.version_id=v.id AND c.artifact_id=d.artifact_id AND c.approved_by IS NOT NULL)))
        FOR SHARE OF p,d").bind(id).bind(user).bind(public).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

pub(in crate::auth) async fn quote(
    tx: &mut Tx<'_>,
    user: Uuid,
    id: Uuid,
    public: bool,
    choice: Choose,
    reserve: bool,
) -> Result<Quote> {
    let mut offer = eligible_offer(tx, user, id, public).await?;
    let billing = addresses::address(tx, user, choice.billing).await?;
    let tax_basis_points: i32 = sqlx::query_scalar(
        "SELECT basis_points FROM studio_service_tax_rules
        WHERE service='digital' AND province=$1::ca_province FOR SHARE",
    )
    .bind(&billing.province)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error(
        StatusCode::CONFLICT,
        "Digital sales tax has not been reviewed for this billing province",
    ))?;
    let (instructions, hold_hours): (String, i32) =
        sqlx::query_as("SELECT transfer_instructions,hold_hours FROM delivery_policy FOR SHARE")
            .fetch_one(&mut **tx)
            .await?;
    if instructions.trim().is_empty() {
        return Err(UNAVAILABLE);
    }
    let price = service_pricing::member_price(
        tx,
        user,
        offer.price_cents,
        offer.price_floor_cents,
        offer.membership_discount,
    )
    .await?;
    offer.price_cents = price.subtotal;
    let promotion = promotions::review_service_price(
        tx,
        user,
        promotions::Service::Digital,
        choice.promo_code.as_deref(),
        price,
        reserve,
    )
    .await?;
    let subtotal = offer.price_cents - promotion.as_ref().map_or(0, |value| value.discount_cents);
    let tax_cents = (subtotal * i64::from(tax_basis_points) + 5000) / 10000;
    let total_cents = subtotal + tax_cents;
    Ok(Quote {
        offer,
        promotion,
        billing,
        tax_basis_points,
        tax_cents,
        total_cents,
        instructions,
        hold_hours,
    })
}

fn version_of(quote: &Quote) -> Result<String> {
    Ok(digest(&encode(quote)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

async fn preview(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Extension(public): Extension<bool>,
    Query(choice): Query<Choose>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    let review = quote(&mut tx, user, id, public, choice, false).await?;
    let mut public = json!({"quote":review,"quote_version":version_of(&review)?,"currency":"CAD"});
    if let Some(offer) = public["quote"]["offer"].as_object_mut() {
        offer.remove("artifact_id");
    }
    Ok(private(public))
}

async fn place(db: &PgPool, user: Uuid, id: Uuid, public: bool, input: Confirm) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let prior:Option<(Uuid,Option<Uuid>)>=sqlx::query_as("SELECT o.id,CASE WHEN $3 THEN s.listing_id WHEN s.listing_id IS NULL THEN s.version_id END FROM commerce_orders o
        LEFT JOIN studio_digital_sales s ON s.order_id=o.id AND o.delivery_method='studio_digital'
        WHERE o.user_id=$1 AND o.checkout_key=$2")
        .bind(user).bind(input.key).bind(public).fetch_optional(&mut *tx).await?;
    if let Some((order, source)) = prior {
        return if source == Some(id) {
            Ok(order)
        } else {
            Err(CHANGED)
        };
    }
    let review = quote(&mut tx, user, id, public, input.choice, true).await?;
    if input.quote_version != version_of(&review)? {
        return Err(CHANGED);
    }
    if let Some(order) = previous_purchase(&mut tx, user, &review).await? {
        return Ok(order);
    }
    let order = Uuid::new_v4();
    let subtotal = review.total_cents - review.tax_cents;
    sqlx::query("INSERT INTO commerce_orders(id,user_id,checkout_key,payment_method,delivery_method,currency,
        subtotal_cents,tax_cents,total_cents,policy_revision,tax_basis_points,location,instructions,expires_at)
        VALUES($1,$2,$3,'bank_transfer','studio_digital','CAD',$4,$5,$6,1,$7,'',$8,now()+make_interval(hours=>$9))")
        .bind(order).bind(user).bind(input.key).bind(subtotal).bind(review.tax_cents).bind(review.total_cents)
        .bind(review.tax_basis_points).bind(&review.instructions).bind(review.hold_hours).execute(&mut *tx).await?;
    store_line(&mut tx, order, &review).await?;
    sqlx::query("UPDATE commerce_orders SET checkout_tax_evidence=$2 WHERE id=$1")
        .bind(order)
        .bind(json!({"physical_lines_tax_cents":0,"digital_lines_tax_cents":review.tax_cents,"shipping_tax_cents":0}))
        .execute(&mut *tx)
        .await?;
    promotions::record_redemption(&mut tx, user, order, review.promotion.as_ref()).await?;
    crate::auth::payments::eligibility::require(&mut tx, order, None).await?;
    if review.total_cents == 0 {
        orders::set_status(&mut tx, order, "paid", Some(user)).await?;
    }
    tx.commit().await?;
    Ok(order)
}

pub(in crate::auth) async fn previous_purchase(
    tx: &mut Tx<'_>,
    user: Uuid,
    review: &Quote,
) -> Result<Option<Uuid>> {
    let offer = &review.offer;
    Ok(sqlx::query_scalar("SELECT o.id FROM studio_digital_sales s JOIN commerce_orders o ON o.id=s.order_id
        WHERE o.user_id=$1 AND s.version_id=$2 AND s.artifact_id=$3 AND s.license=$4
          AND (o.status='awaiting_payment' OR (o.status IN ('paid','fulfilled') AND s.expires_at>now() AND s.revoked_at IS NULL AND s.downloads<s.max_downloads))
        ORDER BY o.created_at DESC LIMIT 1")
        .bind(user).bind(offer.version_id).bind(offer.artifact_id).bind(&offer.license)
        .fetch_optional(&mut **tx).await?)
}

pub(in crate::auth) async fn store_line(
    tx: &mut Tx<'_>,
    order: Uuid,
    review: &Quote,
) -> Result<Uuid> {
    let o = &review.offer;
    let version = o.version_id;
    let subtotal = review.total_cents - review.tax_cents;
    let line = Uuid::new_v4();
    sqlx::query("INSERT INTO commerce_order_lines(id,order_id,studio_version_id,origin,quantity,unit_cents,stock_reserved,specification,checkout_tax_evidence)
        VALUES($1,$2,$3,'studio_digital',1,$4,false,$5::jsonb,$6)").bind(line).bind(order).bind(version)
        .bind(subtotal).bind(encode(&json!({"name":format!("Digital model — {}",o.title),"license":o.license,
            "max_downloads":o.max_downloads,"entitlement_days":o.entitlement_days}))?)
        .bind(json!([{"name":"Digital sales tax","basis_points":review.tax_basis_points,
            "taxable_cents":subtotal,"amount_cents":review.tax_cents}]))
        .execute(&mut **tx).await?;
    sqlx::query("INSERT INTO studio_digital_sales(order_id,version_id,artifact_id,license,max_downloads,entitlement_days,billing_snapshot,license_terms,listing_id,order_line_id)
        VALUES($1,$2,$3,$4,$5,$6,$7::jsonb,$8,$9,$10)")
        .bind(order).bind(version).bind(o.artifact_id).bind(&o.license).bind(o.max_downloads).bind(o.entitlement_days)
        .bind(encode(&review.billing)?).bind(&o.license_terms).bind(o.listing_id).bind(line).execute(&mut **tx).await?;
    cart::remove_purchased(
        tx,
        order,
        if o.listing_id.is_some() {
            "public_digital"
        } else {
            "private_digital"
        },
        o.listing_id.unwrap_or(version),
    )
    .await?;
    Ok(line)
}

async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Extension(public): Extension<bool>,
    Json(input): Json<Confirm>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    Ok(private(
        json!({"id":place(&db,user,id,public,input).await?}),
    ))
}

pub(in crate::auth) async fn account_paid_order(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    sqlx::query("UPDATE studio_digital_sales SET activated_at=now(),expires_at=now()+make_interval(days=>entitlement_days)
        WHERE order_id=$1 AND activated_at IS NULL").bind(order).execute(&mut **tx).await?;
    Ok(())
}

pub(in crate::auth) async fn hold_for_refund(
    tx: &mut Tx<'_>,
    order: Uuid,
    amount: i64,
) -> Result<()> {
    let total: Option<i64> = sqlx::query_scalar(
        "SELECT o.total_cents FROM commerce_orders o
        WHERE o.id=$1 AND EXISTS(SELECT 1 FROM studio_digital_sales d WHERE d.order_id=o.id)",
    )
    .bind(order)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(total) = total {
        if total != amount {
            return Err(Error(
                StatusCode::CONFLICT,
                "Digital deliverables can only be refunded in full",
            ));
        }
        sqlx::query("UPDATE studio_digital_sales SET revoked_at=now() WHERE order_id=$1")
            .bind(order)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub(in crate::auth) async fn release_refund_hold(tx: &mut Tx<'_>, order: Uuid) -> Result<()> {
    sqlx::query("UPDATE studio_digital_sales SET revoked_at=NULL WHERE order_id=$1")
        .bind(order)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn listing(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(d) ORDER BY created_at DESC),'[]')::text FROM (
        SELECT o.id,s.order_line_id,o.created_at,o.status,s.license,s.license_terms,s.max_downloads,s.downloads,s.expires_at,
          s.revoked_at IS NOT NULL AS revoked,coalesce(line.specification->>'name',f.name) AS name
        FROM studio_digital_sales s JOIN commerce_orders o ON o.id=s.order_id
        JOIN studio_files f ON f.id=s.artifact_id JOIN commerce_order_lines line ON line.id=s.order_line_id
        WHERE o.user_id=$1 ORDER BY o.created_at DESC,s.order_line_id LIMIT 100
        ) d").bind(user).fetch_one(&db).await?;
    Ok(private(parse(&raw)?))
}

async fn consume(db: &PgPool, user: Uuid, id: Uuid, by_line: bool) -> Result<files::File> {
    let mut tx = db.begin().await?;
    let order: Uuid = sqlx::query_scalar(
        "SELECT o.id FROM commerce_orders o JOIN studio_digital_sales s ON s.order_id=o.id
         WHERE o.user_id=$2 AND (CASE WHEN $3 THEN s.order_line_id=$1 ELSE s.order_id=$1 END)
         FOR UPDATE OF o",
    )
    .bind(id)
    .bind(user)
    .bind(by_line)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM stripe_order_disputes WHERE order_id=$1 AND status NOT IN ('won','warning_closed','prevented'))",
    )
    .bind(order)
    .fetch_one(&mut *tx)
    .await?
    {
        return Err(MISSING);
    }
    let file: Uuid = sqlx::query_scalar(
        "UPDATE studio_digital_sales s SET downloads=downloads+1
        WHERE (CASE WHEN $3 THEN s.order_line_id=$1 ELSE s.order_id=$1 END)
          AND s.expires_at>now() AND s.revoked_at IS NULL AND s.downloads<s.max_downloads
          AND EXISTS(SELECT 1 FROM commerce_orders o WHERE o.id=s.order_id AND o.user_id=$2
              AND o.status IN ('paid','fulfilled') AND ($3 OR o.delivery_method='studio_digital'))
        RETURNING artifact_id",
    )
    .bind(id)
    .bind(user)
    .bind(by_line)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let f = sqlx::query_as(
        "SELECT name,mime,contents FROM studio_files WHERE id=$1 AND kind='digital_deliverable'",
    )
    .bind(file)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    tx.commit().await?;
    Ok(f)
}

async fn download(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Extension(by_line): Extension<bool>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let file = consume(&db, user, id, by_line).await?;
    Ok((
        [
            ("cache-control", "private, no-store"),
            ("content-disposition", "attachment; filename=\"model.glb\""),
            ("content-type", "model/gltf-binary"),
            ("x-content-type-options", "nosniff"),
        ],
        file.contents,
    )
        .into_response())
}

async fn upload(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(version): Path<Uuid>,
    body: Bytes,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "studio.configure").await?;
    staff::permission(&db, &h, "studio.review").await?;
    let (project, user): (Uuid, Uuid) = sqlx::query_as(
        "SELECT p.id,p.user_id FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
        WHERE v.id=$1 AND p.state<>'deleted'",
    )
    .bind(version)
    .fetch_optional(&db)
    .await?
    .ok_or(MISSING)?;
    let body = tokio::task::spawn_blocking(move || {
        geometry::read("model/gltf-binary", &body)?;
        Ok::<_, Error>(body.to_vec())
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    projects::lock(&mut tx, project, user).await?;
    let old: Option<Uuid> = sqlx::query_scalar(
        "SELECT artifact_id FROM studio_digital_policies WHERE version_id=$1 AND NOT EXISTS (SELECT 1 FROM studio_completed_design_versions WHERE version_id=$1) FOR UPDATE",
    )
    .bind(version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let id = Uuid::new_v4();
    files::store(
        &mut tx,
        project,
        id,
        "digital_deliverable",
        files::File {
            name: "model.glb".into(),
            mime: "model/gltf-binary".into(),
            contents: body,
        },
    )
    .await?;
    sqlx::query("UPDATE studio_digital_policies SET artifact_id=$2 WHERE version_id=$1")
        .bind(version)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if let Some(old) = old {
        sqlx::query(
            "DELETE FROM studio_files WHERE id=$1 AND kind='digital_deliverable'
            AND NOT EXISTS(SELECT 1 FROM studio_digital_sales WHERE artifact_id=$1)",
        )
        .bind(old)
        .execute(&mut *tx)
        .await?;
    }
    audit(
        &mut tx,
        actor,
        "studio.digital.deliverable",
        json!({"version":version,"artifact":id}),
    )
    .await?;
    tx.commit().await?;
    Ok(private(json!({"saved":true})))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/studio/versions/{id}/digital",
            get(preview).post(confirm).layer(Extension(false)),
        )
        .route(
            "/api/studio/digital/listings/{id}",
            get(preview).post(confirm).layer(Extension(true)),
        )
        .route("/api/studio/digital/downloads", get(listing))
        .route(
            "/api/studio/digital/downloads/{order}",
            post(download).layer(Extension(false)),
        )
        .route(
            "/api/studio/digital/downloads/lines/{id}",
            post(download).layer(Extension(true)),
        )
        .route(
            "/api/admin/studio/versions/{id}/digital-deliverable",
            put(upload).layer(DefaultBodyLimit::max(files::MAX_MODEL)),
        )
}

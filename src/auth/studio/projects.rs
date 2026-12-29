use super::*;
use axum::{
    extract::{Path, Query},
    routing::patch,
};
use sqlx::FromRow;

#[derive(FromRow)]
pub(super) struct Project {
    pub id: Uuid,
    pub method: String,
    pub revision: i64,
    pub specification: String,
    pub summary: String,
    pub active_version: Option<Uuid>,
}

pub(super) async fn owned(db: &PgPool, project: Uuid, user: Uuid) -> Result<Project> {
    sqlx::query_as(
        "SELECT id,user_id,title,method,state,revision,specification::text AS specification,summary,active_version
         FROM studio_projects WHERE id=$1 AND user_id=$2 AND state<>'deleted'",
    ).bind(project).bind(user).fetch_optional(db).await?.ok_or(MISSING)
}

pub(super) async fn lock(tx: &mut Tx<'_>, project: Uuid, user: Uuid) -> Result<Project> {
    sqlx::query_as(
        "SELECT id,user_id,title,method,state,revision,specification::text AS specification,summary,active_version
         FROM studio_projects WHERE id=$1 AND user_id=$2 AND state='draft' FOR UPDATE",
    ).bind(project).bind(user).fetch_optional(&mut **tx).await?.ok_or(MISSING)
}

#[derive(Deserialize)]
struct NewProject {
    title: String,
    method: String,
    product: Option<Uuid>,
    variant: Option<Uuid>,
}

#[derive(Deserialize)]
struct Search {
    q: Option<String>,
    page: Option<i32>,
    state: Option<String>,
}

async fn listing(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(input): Query<Search>,
) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let q = clean(input.q.as_deref().unwrap_or(""), 120, true)?;
    let page = input.page.unwrap_or(1);
    let state = input.state.as_deref().unwrap_or("draft");
    if !(1..=100).contains(&page) || !matches!(state, "draft" | "archived" | "all") {
        return Err(bad());
    }
    let result: String = sqlx::query_scalar(
        "SELECT coalesce(json_agg(row),'[]')::text FROM
         (SELECT id,title,method,state,updated_at FROM studio_projects
          WHERE user_id=$1 AND state<>'deleted' AND ($2='all' OR state=$2)
          AND strpos(lower(title),lower($3))>0 ORDER BY updated_at DESC,id LIMIT 26 OFFSET $4) row",
    )
    .bind(user)
    .bind(state)
    .bind(q)
    .bind((page - 1) * 25)
    .fetch_one(&db)
    .await?;
    let mut rows: Vec<Value> = serde_json::from_str(&result).map_err(|_| UNAVAILABLE)?;
    let more = rows.len() > 25;
    rows.truncate(25);
    Ok(private(
        json!({"items":rows,"has_more":more&&page<100,"page":page}),
    ))
}

async fn new_project(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<NewProject>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let title = clean(&input.title, 120, false)?;
    if !matches!(
        input.method.as_str(),
        "text" | "image" | "multiview" | "upload" | "catalog" | "professional"
    ) || (input.method == "catalog") != input.product.is_some()
        || (input.variant.is_some() && input.product.is_none())
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let allowed:bool=sqlx::query_scalar(
        "SELECT studio_settings.enabled AND CASE $2 WHEN 'catalog' THEN catalog WHEN 'upload' THEN uploaded_models
           WHEN 'professional' THEN professional WHEN 'text' THEN t.text_enabled
           WHEN 'image' THEN t.image_enabled WHEN 'multiview' THEN t.multiview_enabled ELSE false END
         AND projects_limit>(SELECT count(*) FROM studio_projects WHERE user_id=$1 AND state<>'deleted')
         FROM studio_settings JOIN studio_providers t ON t.name='tripo'",
    ).bind(user).bind(&input.method).fetch_one(&mut *tx).await?;
    if !allowed {
        return Err(UNAVAILABLE);
    }
    let catalog: Option<String> = if let Some(product) = input.product {
        Some(sqlx::query_scalar(
            "SELECT jsonb_build_object('product_name',o.name,'original_sku',o.sku,'material',o.material,
                    'height_mm',o.height_mm,'width_mm',o.width_mm,'depth_mm',o.depth_mm,'primary_color',o.color,
                    'surface_finish',o.finish,'slug',o.slug,
                    'has_preview',EXISTS(SELECT 1 FROM catalog_preview_models WHERE product_id=o.product_id))::text
             FROM catalog_sellable_offers o JOIN catalog_customization_rules r ON r.product_id=o.product_id
             WHERE o.product_id=$1 AND o.variant_id IS NOT DISTINCT FROM $2 AND r.studio_enabled",
        ).bind(product).bind(input.variant).fetch_optional(&mut *tx).await?.ok_or(MISSING)?)
    } else {
        None
    };
    let initial = catalog
        .as_deref()
        .map(parse)
        .transpose()?
        .unwrap_or(json!({}));
    let mut values = initial;
    if let Some(fields) = values.as_object_mut() {
        for field in ["original_sku", "slug", "has_preview"] {
            fields.remove(field);
        }
    }
    let spec = spec::validate(values)?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO studio_projects(id,user_id,title,method,catalog_product,catalog_variant,catalog_snapshot,specification)
         VALUES($1,$2,$3,$4,$5,$6,$7::jsonb,$8::jsonb)",
    ).bind(id).bind(user).bind(title).bind(input.method).bind(input.product).bind(input.variant)
        .bind(catalog).bind(encode(&spec)?).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(private(json!({"id":id})))
}

pub(super) async fn detail(
    db: &PgPool,
    project: Uuid,
    customer: Option<Uuid>,
    finance: bool,
) -> Result<Response> {
    let row:Option<String>=sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'id',p.id,'title',p.title,'method',p.method,'state',p.state,'revision',p.revision,
            'specification',p.specification,'catalog',p.catalog_snapshot,'catalog_product',p.catalog_product,
            'assistant_token_override',CASE WHEN $2::uuid IS NULL THEN p.assistant_token_override END,
            'active_version',p.active_version,'generation_opt_in',p.generation_opt_in,'can_manage_usage',$2::uuid IS NULL AND $3,
            'messages',coalesce((SELECT jsonb_agg(m ORDER BY m.created_at,m.id) FROM (
                SELECT id,role,body,created_at FROM studio_messages WHERE project_id=p.id ORDER BY created_at DESC,id DESC LIMIT 150) m),'[]'),
            'files',coalesce((SELECT jsonb_agg(f ORDER BY f.created_at) FROM (
                SELECT id,name,kind,mime,created_at FROM studio_files WHERE project_id=p.id AND kind IN ('reference','uploaded')) f),'[]'),
            'jobs',coalesce((SELECT jsonb_agg(
                jsonb_build_object('id',j.id,'operation',j.operation,'status',j.status,'progress',j.progress,'created_at',j.created_at)
                || CASE WHEN $2::uuid IS NULL THEN jsonb_build_object('credit_state',j.credit_state,
                    'provider_task',j.provider_task,'polls',j.polls,'details',j.details,'updated_at',j.updated_at,
                    'provider',j.provider,'model',j.model,'prompt',j.snapshot->>'prompt') ELSE '{}'::jsonb END
                || CASE WHEN $2::uuid IS NULL AND $3 THEN jsonb_build_object('usage_status',j.usage_status,
                    'estimated_micros',j.quote_micros,'accounted_micros',j.accounted_micros,
                    'provider_cost',j.provider_cost,'provider_currency',j.provider_currency) ELSE '{}'::jsonb END
                ORDER BY j.created_at DESC,j.id) FROM (
                SELECT j.*,u.provider,u.model,u.status AS usage_status,u.quote_micros,u.accounted_micros,
                       u.provider_cost,u.provider_currency FROM studio_jobs j JOIN studio_usage u ON u.id=j.usage_id
                WHERE j.project_id=p.id ORDER BY j.created_at DESC,j.id LIMIT 30) j),'[]'),
            'versions',coalesce((SELECT jsonb_agg(v ORDER BY v.created_at DESC) FROM (
                SELECT x.id,x.parent_id,x.file_id,x.snapshot,x.geometry,x.created_at,x.display_name,x.description,x.metadata_revision,
                       coalesce(x.snapshot->>'operation',(SELECT operation FROM studio_jobs WHERE id=x.job_id),
                           CASE WHEN f.kind='uploaded' THEN 'Model upload' END) AS operation,
                       (SELECT m.snapshot FROM studio_manufacturing_selections m WHERE m.project_id=p.id AND m.version_id=x.id)
                           AS manufacturing_options,
                       EXISTS(SELECT 1 FROM studio_jobs j JOIN studio_usage u ON u.id=j.usage_id AND u.provider='tripo'
                            JOIN studio_providers t ON t.name='tripo' AND t.credential_version=u.credential_version
                            WHERE j.id=x.job_id AND j.project_id=x.project_id AND j.operation='mesh_segmentation'
                              AND j.status='approved' AND j.provider_task IS NOT NULL
                              AND j.created_at>now()-interval '7 days') AS can_complete_mesh,
                       EXISTS(SELECT 1 FROM studio_removable_versions d WHERE d.id=x.id) AS can_delete,
                       EXISTS(SELECT 1 FROM studio_local_export_versions e WHERE e.id=x.id) AS can_export,
                       (SELECT jsonb_build_object('price_cents',CASE WHEN d.membership_discount THEN greatest(d.price_floor_cents,membership_unit_cents(d.price_cents,coalesce((SELECT discount_basis_points FROM effective_membership(p.user_id)),0))) ELSE d.price_cents END,'license',d.license)
                        FROM studio_digital_policies d WHERE d.version_id=x.id AND d.enabled AND d.artifact_id IS NOT NULL AND btrim(d.license_terms)<>''
                          AND (SELECT decision FROM studio_reviews WHERE version_id=x.id ORDER BY id DESC LIMIT 1)='approved'
                          AND (NOT EXISTS(SELECT 1 FROM studio_completed_design_versions WHERE version_id=x.id)
                               OR EXISTS(SELECT 1 FROM studio_professional_digital_conversions c
                                 WHERE c.version_id=x.id AND c.artifact_id=d.artifact_id AND c.approved_by IS NOT NULL))) AS digital,
                       CASE WHEN $2::uuid IS NULL THEN (SELECT jsonb_build_object('id',l.id,'title',l.title,'description',l.description,'published',l.published,'revision',l.revision)
                            FROM studio_public_listings l WHERE l.version_id=x.id) END AS public_listing,
                       CASE WHEN $2::uuid IS NULL THEN (SELECT to_jsonb(d)-'artifact_id'
                          FROM studio_digital_policies d WHERE d.version_id=x.id) END AS digital_configuration,
                       (SELECT jsonb_build_object('decision',r.decision,'note',r.note,'approved_weight_g',r.approved_weight_g) FROM studio_reviews r
                        WHERE r.version_id=x.id ORDER BY r.id DESC LIMIT 1) AS review,
                       coalesce((SELECT jsonb_agg(report ORDER BY report.created_at DESC,report.job_id) FROM (
                           SELECT c.job_id,c.longest_side_mm,c.watertight,c.non_manifold,c.thinwall_ratio,c.created_at,
                                  j.operation,j.status
                           FROM studio_print_checks c JOIN studio_jobs j ON j.id=c.job_id
                           WHERE c.project_id=p.id AND c.version_id=x.id
                           ORDER BY c.created_at DESC,c.job_id LIMIT 5) report),'[]') AS print_checks,
                       (SELECT f.mime FROM studio_conversion_outputs o
                        JOIN studio_files f ON f.id=o.file_id AND f.project_id=o.project_id
                        WHERE o.version_id=x.id AND o.project_id=p.id
                          AND (SELECT decision FROM studio_reviews WHERE version_id=x.id ORDER BY id DESC LIMIT 1)='approved') AS conversion_mime,
                       (f.kind='uploaded' OR $2::uuid IS NULL OR EXISTS(
                           SELECT 1 FROM studio_versions shared JOIN studio_reviews r
                             ON r.id=(SELECT max(id) FROM studio_reviews WHERE version_id=shared.id)
                           WHERE shared.project_id=x.project_id AND shared.file_id=x.file_id
                             AND r.decision='approved')) AS can_preview
                FROM studio_versions x JOIN studio_files f ON f.id=x.file_id WHERE x.project_id=p.id) v),'[]'),
            'orders',coalesce((SELECT jsonb_agg(item ORDER BY item.created_at DESC,item.id) FROM (
                SELECT o.id,o.status,o.total_cents,o.currency,o.created_at,
                       CASE WHEN o.delivery_method='studio_design' THEN 'design'
                            WHEN EXISTS(SELECT 1 FROM commerce_order_lines line JOIN studio_versions version ON version.id=line.studio_version_id
                                WHERE line.order_id=o.id AND version.project_id=p.id AND line.origin='studio_model') THEN 'manufacturing'
                            ELSE 'digital' END AS kind,
                       (SELECT jsonb_build_object('ordered',sum(progress.ordered_quantity),
                            'completed',sum(progress.completed_quantity),'shipped',sum(progress.shipped_quantity),
                            'delivered',sum(progress.delivered_quantity))
                        FROM manufacturing_line_progress progress
                        JOIN commerce_order_lines line ON line.id=progress.order_line_id
                        JOIN studio_versions version ON version.id=line.studio_version_id
                        WHERE line.order_id=o.id AND version.project_id=p.id
                        HAVING count(*)>0) AS production
                FROM commerce_orders o WHERE o.user_id=p.user_id AND $2::uuid IS NOT NULL AND (
                    EXISTS(SELECT 1 FROM studio_quotes q JOIN studio_service_requests r ON r.id=q.request_id
                           WHERE q.id=o.studio_quote_id AND r.project_id=p.id)
                    OR EXISTS(SELECT 1 FROM commerce_order_lines line JOIN studio_versions version ON version.id=line.studio_version_id
                              WHERE line.order_id=o.id AND version.project_id=p.id))
                ORDER BY o.created_at DESC,o.id LIMIT 20) item),'[]'),
            'requests',coalesce((SELECT jsonb_agg(r ORDER BY r.created_at DESC) FROM (
                SELECT s.id,s.kind,s.state,s.version_id,s.created_at,
                       s.specification->'manufacturing_options' AS manufacturing_options,
                       s.specification->>'professional_instructions' AS professional_instructions,
                       s.specification->>'professional_reference_id' AS professional_reference_id,
                       CASE WHEN $2::uuid IS NULL THEN s.assigned_to END AS assigned_to,
                       CASE WHEN $2::uuid IS NULL THEN s.assignment_token END AS assignment_token,
                       CASE WHEN $2::uuid IS NULL THEN s.private_note END AS private_note,
                       (SELECT jsonb_build_object(
                    'id',q.id,'amount_cents',q.amount_cents,'note',q.note,'expires_at',q.expires_at,
                    'deposit_cents',q.deposit_cents,'fees',q.snapshot->'fees','approved_weight_g',q.snapshot->'approved_weight_g',
                    'promotion_eligible',EXISTS (SELECT 1 FROM studio_manufacturing_prices p WHERE p.quote_id=q.id),
                    'quantity',coalesce(q.snapshot->'quantity','1'::jsonb),
                    'assembly_cost',CASE WHEN $2::uuid IS NULL AND q.snapshot#>>'{manufacturing_estimate,source}'='component_assembly'
                        THEN q.snapshot#>'{manufacturing_estimate,production_cost_cents}' END,
                    'decision',(SELECT decision FROM studio_quote_decisions WHERE quote_id=q.id))
                    FROM studio_quotes q WHERE q.request_id=s.id AND q.extra_revision_units IS NULL ORDER BY q.created_at DESC LIMIT 1) quote
                FROM studio_service_requests s WHERE s.project_id=p.id ORDER BY s.created_at DESC LIMIT 30) r),'[]')
           )::text FROM studio_projects p WHERE p.id=$1 AND ($2::uuid IS NULL OR p.user_id=$2) AND p.state<>'deleted'",
    ).bind(project).bind(customer).bind(finance).fetch_optional(db).await?;
    Ok(private(parse(&row.ok_or(MISSING)?)?))
}

async fn get_project(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    detail(&db, id, Some(owner(&db, &h).await?), false).await
}

#[derive(Deserialize)]
struct Update {
    revision: i64,
    title: String,
    specification: Value,
    generation_opt_in: Option<bool>,
}
async fn edit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Update>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let title = clean(&input.title, 120, false)?;
    let spec = encode(&spec::validate(input.specification)?)?;
    let changed=sqlx::query(
        "UPDATE studio_projects SET title=$3,specification=$4::jsonb,revision=revision+1,updated_at=now(),
            generation_opt_in=CASE WHEN method IN ('text','image','multiview') THEN coalesce($6,generation_opt_in) ELSE false END
         WHERE id=$1 AND user_id=$2 AND state='draft' AND revision=$5",
    ).bind(id).bind(user).bind(title).bind(spec).bind(input.revision).bind(input.generation_opt_in).execute(&db).await?;
    if changed.rows_affected() != 1 {
        return Err(CHANGED);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Lifecycle {
    state: String,
}
async fn lifecycle(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Lifecycle>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    if !matches!(input.state.as_str(), "draft" | "archived" | "deleted") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    // Check dependencies after taking the project lock so concurrent writes are visible.
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM studio_projects WHERE id=$1 AND user_id=$2 AND state<>'deleted' FOR UPDATE",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let updated=sqlx::query(
        "UPDATE studio_projects p SET state=$3,revision=revision+1,updated_at=now()
         WHERE id=$1 AND user_id=$2 AND state<>'deleted'
           AND ($3<>'deleted' OR
               (NOT EXISTS(SELECT 1 FROM studio_service_requests WHERE project_id=p.id AND state NOT IN ('declined'))
                AND NOT EXISTS(SELECT 1 FROM studio_jobs WHERE project_id=p.id AND status IN ('queued','submitting','submitted','generating','processing','reconcile'))
                AND NOT EXISTS(SELECT 1 FROM studio_usage WHERE project_id=p.id AND status='reserved')
                AND NOT EXISTS(SELECT 1 FROM studio_slice_jobs WHERE project_id=p.id AND status IN ('queued','running'))
                AND NOT EXISTS(SELECT 1 FROM studio_versions v JOIN studio_digital_policies d ON d.version_id=v.id
                               WHERE v.project_id=p.id)))",
    ).bind(id).bind(user).bind(input.state).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(CHANGED);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn duplicate(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    origin(&h)?;
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let target = Uuid::new_v4();
    let inserted=sqlx::query(
        "INSERT INTO studio_projects(id,user_id,title,method,catalog_product,catalog_variant,catalog_snapshot,specification,summary,copied_from)
         SELECT $3,user_id,left(title,110)||' (copy)',method,catalog_product,catalog_variant,catalog_snapshot,specification,summary,id
         FROM studio_projects p CROSS JOIN studio_settings s WHERE p.id=$1 AND p.user_id=$2 AND p.state<>'deleted'
         AND s.enabled AND s.projects_limit>(SELECT count(*) FROM studio_projects WHERE user_id=$2 AND state<>'deleted')",
    ).bind(id).bind(user).bind(target).execute(&mut *tx).await?;
    if inserted.rows_affected() != 1 {
        return Err(MISSING);
    }
    tx.commit().await?;
    Ok(private(json!({"id":target})))
}

async fn options(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = owner(&db, &h).await?;
    let mut tx = db.begin().await?;
    cost::policy_lock(&mut tx).await?;
    membership::ensure_monthly_credit(&mut tx, user).await?;
    let (free, granted) = cost::allowance(&mut tx, user).await?;
    let settings:String=sqlx::query_scalar(
        "SELECT jsonb_build_object('enabled',s.enabled,'professional',s.professional,'catalog',s.catalog,
          'uploaded_models',s.uploaded_models,'generation_mode',s.generation_mode,'assistant_name',s.assistant_name,'welcome',s.welcome,'pricing',studio_customer_pricing_visibility($1),'suggested_prompts',s.suggested_prompts,
          'required_design_questions',s.required_design_questions,'required_design_questions_by_method',s.required_design_questions_by_method,
          'free_expires_at',(SELECT expires_at FROM studio_free_allowance_policy WHERE user_id=$1),
          'openai',o.enabled AND o.credential_version IS NOT NULL,
          'tripo',t.enabled AND t.credential_version IS NOT NULL,
          'text',t.text_enabled,'image',t.image_enabled,'multiview',t.multiview_enabled,
          'retopology',t.retopology_enabled,'texturing',t.texturing_enabled,'format_conversion',t.format_conversion_enabled,'smart_uv',t.smart_uv_enabled,'print_check',t.print_check_enabled,'print_repair',t.print_repair_enabled,
          'mesh_segmentation',t.mesh_segmentation_enabled,'mesh_completion',t.mesh_completion_enabled,
          'professional_policy',(SELECT to_jsonb(policy)-'singleton' FROM studio_professional_policy policy))::text
         FROM studio_settings s JOIN studio_providers o ON o.name='openai' JOIN studio_providers t ON t.name='tripo'",
    ).bind(user).fetch_one(&mut *tx).await?;
    let mut output = parse(&settings)?;
    output["free"] = json!(free);
    output["granted"] = json!(granted);
    tx.commit().await?;
    Ok(private(output))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/studio", get(options))
        .route("/api/studio/projects", get(listing).post(new_project))
        .route("/api/studio/projects/{id}", get(get_project).put(edit))
        .route("/api/studio/projects/{id}/state", patch(lifecycle))
        .route("/api/studio/projects/{id}/duplicate", post(duplicate))
}

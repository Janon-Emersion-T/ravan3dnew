use super::*;
use axum::extract::{Path, Query};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PERMISSION: &str = "catalog.pricing.manage";

#[derive(Deserialize)]
struct Target {
    variant: Option<Uuid>,
}

#[derive(Deserialize, Serialize)]
struct Settings {
    revision: i64,
    base_cents: i64,
    policy: Value,
    override_cents: Option<i64>,
    reason: String,
}

async fn read(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Query(target): Query<Target>,
) -> Result<Response> {
    staff::permission(&db, &h, PERMISSION).await?;
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('revision',revision,'retail_cents',retail_cents,
        'floor_cents',floor_cents,'settings',inputs) FROM catalog_retail_policy
        WHERE product_id=$1 AND variant_id IS NOT DISTINCT FROM $2",
    )
    .bind(product)
    .bind(target.variant)
    .fetch_optional(&db)
    .await?;
    Ok(delivery::private(
        row.unwrap_or_else(|| json!({"revision":0})),
    ))
}

async fn save(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(product): Path<Uuid>,
    Query(target): Query<Target>,
    Json(input): Json<Settings>,
) -> Result<Response> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, PERMISSION).await?;
    order_expenses::text(&input.reason, 1000)?;
    if !(0..=100_000_000).contains(&input.base_cents) || input.revision < 0 {
        return Err(bad());
    }
    let (retail, floor, member) = manufacturing::pricing::retail_price(
        input.policy.clone(),
        input.base_cents,
        input.override_cents,
    )?;
    let mut tx = db.begin().await?;
    let exists=sqlx::query_scalar::<_,Uuid>("SELECT id FROM catalog_products WHERE id=$1 AND
        ($2::uuid IS NULL OR EXISTS(SELECT 1 FROM catalog_product_variants WHERE product_id=$1 AND id=$2)) FOR UPDATE")
        .bind(product).bind(target.variant).fetch_optional(&mut *tx).await?;
    if exists.is_none() {
        return Err(Error(
            StatusCode::NOT_FOUND,
            "Product or variant unavailable",
        ));
    }
    let revision:Option<i64>=sqlx::query_scalar("SELECT revision FROM catalog_retail_policy WHERE product_id=$1 AND variant_id IS NOT DISTINCT FROM $2")
        .bind(product).bind(target.variant).fetch_optional(&mut *tx).await?;
    if revision.unwrap_or_default() != input.revision {
        return Err(Error(
            StatusCode::CONFLICT,
            "Reload the updated catalog pricing policy",
        ));
    }
    let settings = json!(input);
    sqlx::query("INSERT INTO catalog_retail_policy(product_id,variant_id,revision,inputs,retail_cents,floor_cents,membership_discount)
        VALUES($1,$2,1,$3,$4,$5,$6) ON CONFLICT(product_id,variant_id) DO UPDATE SET
        revision=catalog_retail_policy.revision+1,inputs=excluded.inputs,retail_cents=excluded.retail_cents,
        floor_cents=excluded.floor_cents,membership_discount=excluded.membership_discount")
        .bind(product).bind(target.variant).bind(&settings).bind(retail).bind(floor).bind(member).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'catalog.retail_policy',
        jsonb_build_object('product',$2::uuid,'variant',$3::uuid,'settings',$4::jsonb,'retail_cents',$5::bigint,'floor_cents',$6::bigint))")
        .bind(actor).bind(product).bind(target.variant).bind(settings).bind(retail).bind(floor).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(delivery::private(
        json!({"revision":input.revision+1,"retail_cents":retail,"floor_cents":floor}),
    ))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new().route(
        "/api/admin/catalog/products/{product}/pricing",
        get(read).post(save),
    )
}

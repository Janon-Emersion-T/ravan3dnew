use super::*;

async fn read(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    staff::permission(&db, &h, "commerce.configure").await?;
    let raw:String=sqlx::query_scalar("SELECT jsonb_build_object('policy',to_jsonb(p)-'singleton',
        'zones',(SELECT coalesce(jsonb_agg(to_jsonb(z)-'id' ORDER BY province,postal_prefix),'[]') FROM delivery_zones z),
        'tax_rules',(SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY province),'[]') FROM delivery_tax_rules t),
        'tax_registrations',(SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY province,component),'[]') FROM delivery_tax_registrations r))::text
        FROM delivery_policy p").fetch_one(&db).await?;
    Ok(private(decode(&raw)?))
}

pub(super) async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    event: &str,
    target: Value,
) -> Result<()> {
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,$2,$3::jsonb)")
        .bind(actor)
        .bind(event)
        .bind(target.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn save_policy(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Policy>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    let instructions = input.transfer_instructions.trim();
    if input.stripe_tax_check
        && (!payments::tax::configured()
            || !input
                .stripe_product_tax_code
                .as_deref()
                .is_some_and(payments::tax::code)
            || !input
                .stripe_shipping_tax_code
                .as_deref()
                .is_some_and(payments::tax::code))
    {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "Configure Stripe and two valid tax codes first",
        ));
    }
    if (input.enabled && instructions.is_empty())
        || instructions.len() > 1600
        || !(2..=168).contains(&input.hold_hours)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let updated = sqlx::query(
        "UPDATE delivery_policy SET enabled=$1,transfer_instructions=$2,
        hold_hours=$3,revision=revision+1,stripe_tax_check=$5,stripe_product_tax_code=$6,
        stripe_shipping_tax_code=$7 WHERE revision=$4",
    )
    .bind(input.enabled)
    .bind(instructions)
    .bind(input.hold_hours)
    .bind(input.revision)
    .bind(input.stripe_tax_check)
    .bind(input.stripe_product_tax_code.filter(|v| !v.is_empty()))
    .bind(input.stripe_shipping_tax_code.filter(|v| !v.is_empty()))
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(CONFLICT);
    }
    audit(
        &mut tx,
        actor,
        "commerce.delivery.policy",
        json!({"enabled":input.enabled,"hold_hours":input.hold_hours,"stripe_tax_check":input.stripe_tax_check}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn revise(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
    sqlx::query("UPDATE delivery_policy SET revision=revision+1")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn save_zone(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut z): Json<Zone>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    z.name = addresses::clean(&z.name, 100, false)?;
    z.carrier = addresses::clean(&z.carrier, 100, false)?;
    z.province = z.province.trim().to_ascii_uppercase();
    z.postal_prefix = z.postal_prefix.trim().to_ascii_uppercase();
    if !addresses::province(&z.province)
        || (!z.postal_prefix.is_empty()
            && (z.postal_prefix.len() != 3
                || addresses::postal(&format!("{} 1A1", z.postal_prefix), &z.province).is_err()))
        || !(0..=1_000_000).contains(&z.base_cents)
        || !(0..=1_000_000).contains(&z.per_kg_cents)
        || z.free_from_cents.is_some_and(|n| n < 0)
        || !(0..=50_000).contains(&z.tare_g)
        || !(1..=50_000).contains(&z.max_gross_g)
        || z.max_gross_g <= z.tare_g
        || [z.length_mm, z.width_mm, z.height_mm]
            .iter()
            .any(|n| !(1..=2000).contains(n))
        || !(0..=100).contains(&z.padding_mm)
        || z.padding_mm * 2 >= z.length_mm.min(z.width_mm).min(z.height_mm)
        || !(0..=100_000).contains(&z.dim_divisor)
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    revise(&mut tx).await?;
    sqlx::query("INSERT INTO delivery_zones(id,province,postal_prefix,enabled,name,carrier,base_cents,per_kg_cents,
            free_from_cents,tare_g,max_gross_g,length_mm,width_mm,height_mm,padding_mm,dim_divisor)
        VALUES($1,$2::ca_province,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
        ON CONFLICT(province,postal_prefix) DO UPDATE SET enabled=excluded.enabled,name=excluded.name,carrier=excluded.carrier,
        base_cents=excluded.base_cents,per_kg_cents=excluded.per_kg_cents,free_from_cents=excluded.free_from_cents,
        tare_g=excluded.tare_g,max_gross_g=excluded.max_gross_g,length_mm=excluded.length_mm,width_mm=excluded.width_mm,
        height_mm=excluded.height_mm,padding_mm=excluded.padding_mm,dim_divisor=excluded.dim_divisor")
        .bind(Uuid::new_v4()).bind(&z.province).bind(&z.postal_prefix).bind(z.enabled).bind(&z.name).bind(&z.carrier)
        .bind(z.base_cents).bind(z.per_kg_cents).bind(z.free_from_cents).bind(z.tare_g).bind(z.max_gross_g)
        .bind(z.length_mm).bind(z.width_mm).bind(z.height_mm).bind(z.padding_mm).bind(z.dim_divisor)
        .execute(&mut *tx).await?;
    audit(&mut tx, actor, "commerce.delivery.zone", json!(z)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_tax(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(mut r): Json<TaxRule>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    r.province = r.province.trim().to_ascii_uppercase();
    if !addresses::province(&r.province)
        || [r.gst_bps, r.hst_bps, r.pst_bps, r.qst_bps]
            .iter()
            .any(|n| !(0..=3000).contains(n))
        || (r.hst_bps > 0 && (r.gst_bps != 0 || r.pst_bps != 0 || r.qst_bps != 0))
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    revise(&mut tx).await?;
    sqlx::query("INSERT INTO delivery_tax_rules(province,gst_bps,hst_bps,pst_bps,qst_bps,gst_shipping,hst_shipping,pst_shipping,qst_shipping)
        VALUES($1::ca_province,$2,$3,$4,$5,$6,$7,$8,$9)
        ON CONFLICT(province) DO UPDATE SET gst_bps=excluded.gst_bps,hst_bps=excluded.hst_bps,pst_bps=excluded.pst_bps,
        qst_bps=excluded.qst_bps,gst_shipping=excluded.gst_shipping,hst_shipping=excluded.hst_shipping,
        pst_shipping=excluded.pst_shipping,qst_shipping=excluded.qst_shipping")
        .bind(&r.province).bind(r.gst_bps).bind(r.hst_bps).bind(r.pst_bps).bind(r.qst_bps)
        .bind(r.gst_shipping).bind(r.hst_shipping).bind(r.pst_shipping).bind(r.qst_shipping)
        .execute(&mut *tx).await?;
    audit(
        &mut tx,
        actor,
        "commerce.delivery.destination_tax",
        json!(r),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/admin/commerce/delivery", get(read).post(save_policy))
        .route("/api/admin/commerce/delivery/zones", post(save_zone))
        .route("/api/admin/commerce/delivery/taxes", post(save_tax))
}

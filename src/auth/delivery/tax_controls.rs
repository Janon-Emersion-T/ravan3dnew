use super::*;

#[derive(Deserialize)]
struct Registration {
    province: String,
    component: String,
    registration_reference: String,
    starts_on: chrono::NaiveDate,
    expires_on: Option<chrono::NaiveDate>,
    enabled: bool,
}

#[derive(Deserialize)]
struct Exemption {
    user_id: Uuid,
    province: String,
    component: String,
    evidence_reference: String,
    starts_on: chrono::NaiveDate,
    expires_on: chrono::NaiveDate,
    enabled: bool,
}

fn valid_scope(province: &str, component: &str) -> Result<()> {
    if !addresses::province(province) || !matches!(component, "GST" | "HST" | "PST" | "QST") {
        return Err(bad());
    }
    Ok(())
}

async fn save_registration(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Registration>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    valid_scope(&input.province, &input.component)?;
    if input.expires_on.is_some_and(|end| end < input.starts_on) {
        return Err(bad());
    }
    let reference = addresses::clean(&input.registration_reference, 120, false)?;
    let mut tx = db.begin().await?;
    configuration::revise(&mut tx).await?;
    sqlx::query("INSERT INTO delivery_tax_registrations(province,component,registration_reference,starts_on,expires_on,enabled)
                 VALUES($1::ca_province,$2,$3,$4,$5,$6)
                 ON CONFLICT(province,component) DO UPDATE SET registration_reference=excluded.registration_reference,
                     starts_on=excluded.starts_on,expires_on=excluded.expires_on,enabled=excluded.enabled")
        .bind(&input.province).bind(&input.component).bind(reference).bind(input.starts_on).bind(input.expires_on)
        .bind(input.enabled).execute(&mut *tx).await?;
    configuration::audit(
        &mut tx,
        actor,
        "commerce.delivery.tax_registration",
        json!({"province":input.province,"component":input.component,"starts_on":input.starts_on,
            "expires_on":input.expires_on,"enabled":input.enabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_exemption(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(input): Json<Exemption>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = staff::permission(&db, &h, "commerce.configure").await?;
    valid_scope(&input.province, &input.component)?;
    if input.expires_on < input.starts_on {
        return Err(bad());
    }
    let reference = addresses::clean(&input.evidence_reference, 120, false)?;
    let mut tx = db.begin().await?;
    configuration::revise(&mut tx).await?;
    let exemption = Uuid::new_v4();
    let updated = sqlx::query(
        "INSERT INTO delivery_tax_exemptions(id,user_id,province,component,evidence_reference,starts_on,expires_on,enabled)
         SELECT $1,$2,$3::ca_province,$4,$5,$6,$7,$8 WHERE EXISTS(SELECT 1 FROM users WHERE id=$2)
         ON CONFLICT(user_id,province,component) DO UPDATE SET id=excluded.id,evidence_reference=excluded.evidence_reference,
             starts_on=excluded.starts_on,expires_on=excluded.expires_on,enabled=excluded.enabled",
    ).bind(exemption).bind(input.user_id).bind(&input.province).bind(&input.component)
        .bind(reference).bind(input.starts_on).bind(input.expires_on).bind(input.enabled).execute(&mut *tx).await?;
    if updated.rows_affected() == 0 {
        return Err(MISSING);
    }
    configuration::audit(
        &mut tx,
        actor,
        "commerce.delivery.tax_exemption",
        json!({"exemption":exemption,"customer":input.user_id,"province":input.province,"component":input.component,
            "starts_on":input.starts_on,"expires_on":input.expires_on,"enabled":input.enabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    province: &str,
    taxes: &mut Vec<Tax>,
) -> Result<Vec<Uuid>> {
    let date = chrono::Utc::now().date_naive();
    let registrations: Vec<(String, bool)> = sqlx::query_as(
        "SELECT component,enabled AND starts_on<=$2 AND (expires_on IS NULL OR expires_on>=$2)
         FROM delivery_tax_registrations WHERE province=$1::ca_province",
    )
    .bind(province)
    .bind(date)
    .fetch_all(&mut **tx)
    .await?;
    let exemptions: Vec<(String,Uuid)> = sqlx::query_as(
        "SELECT component,id FROM delivery_tax_exemptions
         WHERE user_id=$1 AND province=$2::ca_province AND enabled AND $3 BETWEEN starts_on AND expires_on",
    ).bind(user).bind(province).bind(date).fetch_all(&mut **tx).await?;
    let mut applied = Vec::new();
    taxes.retain(|tax| {
        if let Some((_, id)) = exemptions
            .iter()
            .find(|(component, _)| component == tax.name)
        {
            applied.push(*id);
            false
        } else {
            true
        }
    });
    if taxes.iter().any(|tax| {
        registrations
            .iter()
            .any(|(component, active)| component == tax.name && !active)
    }) {
        return Err(Error(
            StatusCode::CONFLICT,
            "A destination tax registration requires staff review",
        ));
    }
    Ok(applied)
}

#[derive(Deserialize)]
struct CustomerScope {
    user_id: Uuid,
}

async fn exemptions(
    State(db): State<PgPool>,
    h: HeaderMap,
    Query(scope): Query<CustomerScope>,
) -> Result<Response> {
    staff::permission(&db, &h, "commerce.configure").await?;
    let raw: String = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(to_jsonb(x) ORDER BY x.province,x.component),'[]')::text
         FROM delivery_tax_exemptions x WHERE x.user_id=$1",
    )
    .bind(scope.user_id)
    .fetch_one(&db)
    .await?;
    Ok(private(decode(&raw)?))
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route(
            "/api/admin/commerce/delivery/tax-registrations",
            post(save_registration),
        )
        .route(
            "/api/admin/commerce/delivery/tax-exemptions",
            get(exemptions).post(save_exemption),
        )
}

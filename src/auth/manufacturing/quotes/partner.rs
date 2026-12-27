use super::*;
use axum::extract::Query;

#[derive(Deserialize)]
struct Submission {
    key: Uuid,
    terms: Terms,
}

async fn list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    let raw:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(v ORDER BY created_at DESC,id),'[]')::text FROM (
      SELECT i.id,r.created_at,r.specification,r.expires_at,r.share_model,
          coalesce(r.share_model AND v.geometry->>'coordinate_units'='mm' AND v.geometry->>'solid_volume' IS NOT NULL,false) AS stl_available,
          CASE WHEN i.declined_at IS NOT NULL THEN 'declined'
            WHEN a.invitation_id=i.id THEN 'approved' WHEN r.state='approved' THEN 'closed'
            WHEN r.state='open' AND r.expires_at<=now() THEN 'expired' ELSE r.state END AS state,
          (SELECT coalesce(jsonb_agg(jsonb_build_object('revision',q.revision,'terms',q.terms,
              'total_cents',q.total_cents,'expires_at',q.expires_at,'rejected',q.rejected_at IS NOT NULL)
              ORDER BY q.revision DESC),'[]') FROM manufacturing_quote_responses q WHERE q.invitation_id=i.id) AS quotes,
          (SELECT coalesce(jsonb_agg(jsonb_build_object('side',m.side,'body',m.body,'created_at',m.created_at)
            ORDER BY m.id),'[]') FROM manufacturing_quote_messages m WHERE m.invitation_id=i.id) AS messages
      FROM manufacturing_quote_invitations i JOIN manufacturing_quote_requests r ON r.id=i.request_id
      JOIN studio_versions v ON v.id=r.version_id
      LEFT JOIN manufacturing_approved_quotes a ON a.request_id=r.id
      WHERE i.partner_id=$1 ORDER BY r.created_at DESC LIMIT 50) v")
      .bind(partner).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(delivery::private(delivery::decode(&raw)?))
}

async fn submit(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(mut input): Json<Submission>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    let invite = invitation(&mut tx, id, Some(partner)).await?;
    input.terms.restrictions = note_text(&input.terms.restrictions, 1500, true)?;
    let supplied = json!(input.terms).to_string();
    let previous: Option<bool> = sqlx::query_scalar(
        "SELECT terms=$3::jsonb FROM manufacturing_quote_responses
        WHERE id=$1 AND invitation_id=$2",
    )
    .bind(input.key)
    .bind(id)
    .bind(&supplied)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = previous {
        return if same {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(CLOSED)
        };
    }
    invite.require_open()?;
    let total = input.terms.validate(invite.quantity, Utc::now())?;
    let result=sqlx::query("INSERT INTO manufacturing_quote_responses(id,invitation_id,revision,terms,total_cents,expires_at,submitted_by)
        SELECT $1,$2,coalesce(max(revision),0)+1,$3::jsonb,$4,$5,$6
        FROM manufacturing_quote_responses WHERE invitation_id=$2
        HAVING coalesce(max(revision),0)<100 ON CONFLICT(id) DO NOTHING")
        .bind(input.key).bind(id).bind(supplied).bind(total).bind(input.terms.expires_at).bind(actor)
        .execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Err(CLOSED);
    }
    selection::refresh_automatic(&mut tx, invite.request_id, actor).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decline(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<Message>,
) -> Result<StatusCode> {
    origin(&h)?;
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    let invite = invitation(&mut tx, id, Some(partner)).await?;
    if invite.declined {
        return Ok(StatusCode::NO_CONTENT);
    }
    invite.require_open()?;
    add_message(&mut tx, id, actor, "partner", input).await?;
    sqlx::query("UPDATE manufacturing_quote_invitations SET declined_at=now() WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    selection::refresh_automatic(&mut tx, invite.request_id, actor).await?;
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
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    invitation(&mut tx, id, Some(partner))
        .await?
        .require_open()?;
    add_message(&mut tx, id, actor, "partner", input).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn file(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<portal::FileQuery>,
) -> Result<Response> {
    origin(&h)?;
    let actor = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    let partner = portal::scope(&mut tx, actor).await?;
    let (contents,units):(Vec<u8>,Option<String>)=sqlx::query_as("SELECT f.contents,v.geometry->>'coordinate_units' FROM manufacturing_quote_invitations i
        JOIN manufacturing_quote_requests r ON r.id=i.request_id JOIN studio_versions v ON v.id=r.version_id
        JOIN studio_projects p ON p.id=v.project_id JOIN studio_files f ON f.project_id=p.id AND f.id=v.file_id
        WHERE i.id=$1 AND i.partner_id=$2 AND i.declined_at IS NULL AND r.state='open' AND r.expires_at>now()
         AND r.share_model AND p.state<>'deleted' AND f.mime='model/gltf-binary'
         AND f.kind IN ('uploaded','generated','design')
         AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
        FOR SHARE OF r,p").bind(id).bind(partner).fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let file = portal::attachment(contents, units.as_deref(), query.format).await?;
    audit(&mut tx, actor, partner, "quote_model_download", id).await?;
    tx.commit().await?;
    Ok(file)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/manufacturing/partner/quotes", get(list))
        .route(
            "/api/manufacturing/partner/quotes/{id}/respond",
            post(submit),
        )
        .route(
            "/api/manufacturing/partner/quotes/{id}/decline",
            post(decline),
        )
        .route(
            "/api/manufacturing/partner/quotes/{id}/messages",
            post(message),
        )
        .route("/api/manufacturing/partner/quotes/{id}/file", post(file))
}

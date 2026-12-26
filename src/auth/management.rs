use super::*;
use axum::extract::Path;
pub(super) async fn actor(db: &PgPool, h: &HeaderMap) -> Result<Uuid> {
    sqlx::query_scalar("SELECT u.id FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.token_hash=$1 AND s.revoked_at IS NULL AND s.expires_at>now() AND u.status='active' AND u.email_verified_at IS NOT NULL AND ((s.staff_authenticated AND (s.mfa_verified OR NOT EXISTS(SELECT 1 FROM user_mfa mf WHERE mf.user_id=u.id AND mf.enabled_at IS NOT NULL))) OR NOT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=u.id AND r.is_staff))").bind(digest(&cookie(h)?)).fetch_optional(db).await?.ok_or_else(denied)
}
pub(super) async fn sessions(
    State(db): State<PgPool>,
    h: HeaderMap,
) -> Result<Json<serde_json::Value>> {
    let id = actor(&db, &h).await?;
    let rows:Vec<(Uuid,chrono::DateTime<chrono::Utc>,chrono::DateTime<chrono::Utc>,bool)>=sqlx::query_as("SELECT id,created_at,expires_at,token_hash=$2 FROM sessions WHERE user_id=$1 AND revoked_at IS NULL AND expires_at>now() ORDER BY created_at DESC").bind(id).bind(digest(&cookie(&h)?)).fetch_all(&db).await?;
    Ok(Json(json!(rows.into_iter().map(|(id,created,expires,current)|json!({"id":id,"created_at":created,"expires_at":expires,"current":current})).collect::<Vec<_>>())))
}
pub(super) async fn revoke(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(sid): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let id = actor(&db, &h).await?;
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE id=$1 AND user_id=$2")
        .bind(sid)
        .bind(id)
        .execute(&db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn users(
    State(db): State<PgPool>,
    h: HeaderMap,
) -> Result<Json<serde_json::Value>> {
    staff::permission(&db, &h, "users.manage").await?;
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id,email,display_name,status FROM users ORDER BY created_at DESC LIMIT 500",
    )
    .fetch_all(&db)
    .await?;
    Ok(Json(json!(rows.into_iter().map(|(id,email,name,status)|json!({"id":id,"email":email,"display_name":name,"status":status})).collect::<Vec<_>>())))
}
#[derive(Deserialize)]
pub(super) struct StatusInput {
    status: String,
}
pub(super) async fn status(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(v): Json<StatusInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = staff::permission(&db, &h, "users.manage").await?;
    if a == id || !matches!(v.status.as_str(), "active" | "suspended" | "disabled") {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let n=sqlx::query("UPDATE users SET status=$2 WHERE id=$1 AND NOT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=users.id AND r.name='Super Admin')").bind(id).bind(&v.status).execute(&mut *tx).await?.rows_affected();
    if n != 1 {
        return Err(denied());
    }
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'user.status',jsonb_build_object('target',$2::text,'status',$3::text))").bind(a).bind(id.to_string()).bind(v.status).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn audit(
    State(db): State<PgPool>,
    h: HeaderMap,
) -> Result<Json<serde_json::Value>> {
    staff::permission(&db, &h, "audit.read").await?;
    let rows: Vec<(i64, Option<Uuid>, String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT id,user_id,event,created_at FROM auth_audit_logs ORDER BY id DESC LIMIT 200",
    )
    .fetch_all(&db)
    .await?;
    Ok(Json(json!(rows.into_iter().map(|(id,user,event,time)|json!({"id":id,"user_id":user,"event":event,"created_at":time})).collect::<Vec<_>>())))
}

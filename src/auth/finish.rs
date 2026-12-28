use super::*;
use serde_json::Value;
async fn superadmin(db: &PgPool, h: &HeaderMap) -> Result<Uuid> {
    let id = staff::permission(db, h, "roles.manage").await?;
    let ok:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=$1 AND r.name='Super Admin')").bind(id).fetch_one(db).await?;
    if !ok {
        return Err(denied());
    }
    Ok(id)
}
#[derive(Deserialize)]
pub(super) struct Password {
    current: String,
    password: String,
}
pub(super) async fn password(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Password>,
) -> Result<StatusCode> {
    origin(&h)?;
    let id = management::actor(&db, &h).await?;
    limit(&db, &format!("change:{id}")).await?;
    let mut tx = db.begin().await?;
    let old: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if !verify(v.current, old).await {
        return Err(denied());
    }
    let pw = hash(v.password).await?;
    sqlx::query("UPDATE users SET password_hash=$2 WHERE id=$1")
        .bind(id)
        .bind(pw)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'password.change')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn revoke_all(State(db): State<PgPool>, h: HeaderMap) -> Result<StatusCode> {
    origin(&h)?;
    let id = management::actor(&db, &h).await?;
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn roles(State(db): State<PgPool>, h: HeaderMap) -> Result<Json<Value>> {
    superadmin(&db, &h).await?;
    let v:Value=sqlx::query_scalar("SELECT COALESCE(jsonb_agg(jsonb_build_object('id',r.id,'name',r.name,'permissions',(SELECT COALESCE(jsonb_agg(p.name),'[]'::jsonb) FROM role_permissions rp JOIN permissions p ON p.id=rp.permission_id WHERE rp.role_id=r.id)) ORDER BY r.id),'[]'::jsonb) FROM roles r").fetch_one(&db).await?;
    Ok(Json(v))
}
#[derive(Deserialize)]
pub(super) struct Role {
    name: String,
    permissions: Vec<String>,
}
pub(super) async fn role_create(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Role>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = superadmin(&db, &h).await?;
    let name = v.name.trim();
    if name.is_empty() || name.len() > 80 || v.permissions.len() > 50 {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    let id: i64 =
        sqlx::query_scalar("INSERT INTO roles(name,is_staff) VALUES($1,true) RETURNING id")
            .bind(name)
            .fetch_one(&mut *tx)
            .await?;
    for p in v.permissions {
        if sqlx::query("INSERT INTO role_permissions SELECT $1,id FROM permissions WHERE name=$2 ON CONFLICT DO NOTHING").bind(id).bind(p).execute(&mut *tx).await?.rows_affected()!=1{return Err(bad())}
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'role.create')")
        .bind(a)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::CREATED)
}
#[derive(Deserialize)]
pub(super) struct Invite {
    email: String,
    role_id: i64,
}
pub(super) async fn invite(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Invite>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = superadmin(&db, &h).await?;
    let e = email(&v.email)?;
    let t = token();
    let mut tx = db.begin().await?;
    let n=sqlx::query("INSERT INTO staff_invitations(token_hash,email,role_id,invited_by,expires_at) SELECT $1,$2,id,$3,now()+interval '24 hours' FROM roles WHERE id=$4 AND is_staff AND name<>'Super Admin'").bind(digest(&t)).bind(&e).bind(a).bind(v.role_id).execute(&mut *tx).await?.rows_affected();
    if n != 1 {
        return Err(bad());
    }
    sqlx::query("INSERT INTO email_outbox(id,recipient,subject,body) VALUES($1,$2,$3,$4)")
        .bind(Uuid::new_v4())
        .bind(e)
        .bind("Ravan3D staff invitation")
        .bind(format!(
            "{}/staff-invite/#{}",
            std::env::var("APP_URL").map_err(|_| bad())?,
            t
        ))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::ACCEPTED)
}
#[derive(Deserialize)]
pub(super) struct Accept {
    token: String,
    password: String,
    display_name: String,
}
pub(super) async fn accept(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Accept>,
) -> Result<StatusCode> {
    origin(&h)?;
    if v.token.len() != 64 || v.display_name.trim().is_empty() || v.display_name.len() > 100 {
        return Err(bad());
    }
    limit(&db, &format!("invite:{}", v.token)).await?;
    let pw = hash(v.password).await?;
    let mut tx = db.begin().await?;
    let (e,r):(String,i64)=sqlx::query_as("UPDATE staff_invitations SET used_at=now() WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now() AND EXISTS(SELECT 1 FROM roles WHERE id=role_id AND is_staff AND name<>'Super Admin') RETURNING email,role_id").bind(digest(&v.token)).fetch_optional(&mut *tx).await?.ok_or_else(bad)?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name,email_verified_at) VALUES($1,$2,$3,$4,now())").bind(id).bind(e).bind(pw).bind(v.display_name.trim()).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO user_roles(user_id,role_id) VALUES($1,$2)")
        .bind(id)
        .bind(r)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::CREATED)
}
pub async fn worker(db: PgPool) {
    loop {
        if let Err(e) = deliver(&db).await {
            eprintln!("Outbox database error: {e}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    }
}
async fn deliver(db: &PgPool) -> std::result::Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    let row:Option<(Uuid,String,String,String)>=sqlx::query_as("SELECT id,recipient,subject,body FROM email_outbox WHERE sent_at IS NULL AND next_attempt_at<=now() AND attempts<8 ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED").fetch_optional(&mut *tx).await?;
    if let Some((id, to, subject, body)) = row {
        let ok = matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                mail(&to, &subject, body)
            )
            .await,
            Ok(Ok(()))
        );
        if ok {
            sqlx::query("UPDATE email_outbox SET sent_at=now(),body='' WHERE id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query("UPDATE email_outbox SET attempts=attempts+1,last_failed_at=now(),next_attempt_at=now()+interval '1 minute' * power(2,attempts) WHERE id=$1").bind(id).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct RoleEdit {
    name: String,
    permissions: Vec<String>,
}
async fn lock_roles(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(826032)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
pub(super) async fn edit_role(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
    Json(v): Json<RoleEdit>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = superadmin(&db, &h).await?;
    let name = v.name.trim();
    if name.eq_ignore_ascii_case("Super Admin")
        || name.is_empty()
        || name.len() > 80
        || v.permissions.len() > 50
    {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    lock_roles(&mut tx).await?;
    if sqlx::query("UPDATE roles SET name=$2 WHERE id=$1 AND is_staff AND name<>'Super Admin'")
        .bind(id)
        .bind(name)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        != 1
    {
        return Err(denied());
    }
    sqlx::query("DELETE FROM role_permissions WHERE role_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for p in v.permissions {
        if sqlx::query("INSERT INTO role_permissions SELECT $1,id FROM permissions WHERE name=$2 ON CONFLICT DO NOTHING").bind(id).bind(p).execute(&mut *tx).await?.rows_affected()!=1{return Err(bad())}
    }
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE revoked_at IS NULL AND user_id IN (SELECT user_id FROM user_roles WHERE role_id=$1)").bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'role.edit',jsonb_build_object('role_id',$2::bigint))").bind(a).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn delete_role(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = superadmin(&db, &h).await?;
    let mut tx = db.begin().await?;
    lock_roles(&mut tx).await?;
    if sqlx::query("DELETE FROM roles WHERE id=$1 AND is_staff AND name<>'Super Admin' AND NOT EXISTS(SELECT 1 FROM user_roles WHERE role_id=$1) AND NOT EXISTS(SELECT 1 FROM staff_invitations WHERE role_id=$1)").bind(id).execute(&mut *tx).await?.rows_affected()!=1{return Err(bad())}
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'role.delete',jsonb_build_object('role_id',$2::bigint))").bind(a).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
pub(super) struct AssignRoles {
    role_ids: Vec<i64>,
}
pub(super) async fn assigned_roles(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> Result<Json<Vec<i64>>> {
    superadmin(&db, &h).await?;
    Ok(Json(
        sqlx::query_scalar("SELECT role_id FROM user_roles WHERE user_id=$1 ORDER BY role_id")
            .bind(id)
            .fetch_all(&db)
            .await?,
    ))
}
pub(super) async fn assign_roles(
    State(db): State<PgPool>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
    Json(v): Json<AssignRoles>,
) -> Result<StatusCode> {
    origin(&h)?;
    let a = superadmin(&db, &h).await?;
    if a == id || v.role_ids.is_empty() || v.role_ids.len() > 50 {
        return Err(bad());
    }
    let mut tx = db.begin().await?;
    lock_roles(&mut tx).await?;
    let target: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if target.is_none() {
        return Err(bad());
    }
    let protected:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=$1 AND r.name='Super Admin')").bind(id).fetch_one(&mut *tx).await?;
    if protected {
        return Err(denied());
    }
    sqlx::query("DELETE FROM user_roles WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for role in v.role_ids {
        if sqlx::query("INSERT INTO user_roles SELECT $1,id FROM roles WHERE id=$2 AND name<>'Super Admin' ON CONFLICT DO NOTHING").bind(id).bind(role).execute(&mut *tx).await?.rows_affected()!=1{return Err(bad())}
    }
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event,details) VALUES($1,'user.roles',jsonb_build_object('target',$2::text))").bind(a).bind(id.to_string()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

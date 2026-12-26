use super::*;
#[derive(Deserialize)]
pub(super) struct EmailInput {
    email: String,
}
#[derive(Deserialize)]
pub(super) struct ResetInput {
    token: String,
    password: String,
}
pub(super) async fn forgot(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<EmailInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    let e = email(&v.email)?;
    limit(&db, &format!("forgot:{e}")).await?;
    let mut tx = db.begin().await?;
    let id:Option<Uuid>=sqlx::query_scalar("SELECT id FROM users WHERE email=$1 AND status='active' AND email_verified_at IS NOT NULL FOR UPDATE").bind(&e).fetch_optional(&mut *tx).await?;
    if let Some(id) = id {
        let t = token();
        sqlx::query(
            "UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO password_reset_tokens(token_hash,user_id,expires_at) VALUES($1,$2,now()+interval '30 minutes')").bind(digest(&t)).bind(id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO email_outbox(id,recipient,subject,body) VALUES($1,$2,$3,$4)")
            .bind(Uuid::new_v4())
            .bind(&e)
            .bind("Reset your Ravan3D password")
            .bind(format!(
                "{}/reset-password#{}",
                std::env::var("APP_URL").map_err(|_| bad())?,
                t
            ))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(StatusCode::ACCEPTED)
}
pub(super) async fn reset(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<ResetInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    if v.token.len() != 64 {
        return Err(bad());
    }
    limit(&db, &format!("reset:{}", v.token)).await?;
    let pw = hash(v.password).await?;
    let mut tx = db.begin().await?;
    let id:Uuid=sqlx::query_scalar("SELECT user_id FROM password_reset_tokens WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now()").bind(digest(&v.token)).fetch_optional(&mut *tx).await?.ok_or_else(bad)?;
    let active: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE id=$1 AND status='active' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if active.is_none() {
        return Err(bad());
    }
    let n=sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now()").bind(digest(&v.token)).execute(&mut *tx).await?.rows_affected();
    if n != 1 {
        return Err(bad());
    }
    sqlx::query("UPDATE users SET password_hash=$1 WHERE id=$2")
        .bind(pw)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE password_reset_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'password.reset')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
pub(super) async fn resend(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<EmailInput>,
) -> Result<StatusCode> {
    origin(&h)?;
    let e = email(&v.email)?;
    limit(&db, &format!("resend:{e}")).await?;
    let mut tx = db.begin().await?;
    let id:Option<Uuid>=sqlx::query_scalar("SELECT id FROM users WHERE email=$1 AND status='active' AND email_verified_at IS NULL FOR UPDATE").bind(&e).fetch_optional(&mut *tx).await?;
    if let Some(id) = id {
        let t = token();
        sqlx::query("UPDATE email_verification_tokens SET used_at=now() WHERE user_id=$1 AND used_at IS NULL").bind(id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO email_verification_tokens(token_hash,user_id,expires_at) VALUES($1,$2,now()+interval '24 hours')").bind(digest(&t)).bind(id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO email_outbox(id,recipient,subject,body) VALUES($1,$2,$3,$4)")
            .bind(Uuid::new_v4())
            .bind(&e)
            .bind("Verify your Ravan3D account")
            .bind(format!(
                "{}/verify-email#{}",
                std::env::var("APP_URL").map_err(|_| bad())?,
                t
            ))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(StatusCode::ACCEPTED)
}

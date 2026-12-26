use super::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
fn key() -> Result<aead::LessSafeKey> {
    let k = std::env::var("AUTH_MFA_KEY").map_err(|_| bad())?;
    let bytes = digest(&k);
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| bad())?,
    ))
}
fn seal(mut data: Vec<u8>) -> Result<Vec<u8>> {
    let mut n = [0u8; 12];
    SystemRandom::new().fill(&mut n).map_err(|_| bad())?;
    key()?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(n),
            aead::Aad::empty(),
            &mut data,
        )
        .map_err(|_| bad())?;
    let mut out = n.to_vec();
    out.extend(data);
    Ok(out)
}
fn open(data: Vec<u8>) -> Result<Vec<u8>> {
    if data.len() < 28 {
        return Err(bad());
    }
    let n: [u8; 12] = data[..12].try_into().map_err(|_| bad())?;
    let mut b = data[12..].to_vec();
    Ok(key()?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(n),
            aead::Aad::empty(),
            &mut b,
        )
        .map_err(|_| bad())?
        .to_vec())
}
fn step() -> i64 {
    chrono::Utc::now().timestamp() / 30
}
fn otp(secret: &[u8], step: i64) -> String {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = ring::hmac::sign(&k, &(step as u64).to_be_bytes());
    let b = tag.as_ref();
    let i = (b[19] & 15) as usize;
    format!(
        "{:06}",
        (u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) & 0x7fffffff) % 1000000
    )
}
fn base32(b: &[u8]) -> String {
    let mut out = String::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for &v in b {
        acc = (acc << 8) | v as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}
#[derive(Deserialize)]
pub(super) struct StaffLogin {
    email: String,
    password: String,
    code: Option<String>,
}
pub(super) async fn login_staff(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<StaffLogin>,
) -> Result<Response> {
    origin(&h)?;
    let e = email(&v.email)?;
    limit(&db, &format!("staff:{e}")).await?;
    let (id,pw):(Uuid,String)=sqlx::query_as("SELECT u.id,u.password_hash FROM users u WHERE email=$1 AND status='active' AND email_verified_at IS NOT NULL AND EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=u.id AND r.is_staff)").bind(&e).fetch_optional(&db).await?.ok_or_else(denied)?;
    if !verify(v.password, pw).await {
        return Err(denied());
    }
    let mut tx = db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let row: Option<(Vec<u8>, Option<i64>)> = sqlx::query_as("SELECT encrypted_secret,last_used_step FROM user_mfa WHERE user_id=$1 AND enabled_at IS NOT NULL FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    let mfa_verified = row.is_some();
    if let Some((encrypted, last)) = row {
        let secret = open(encrypted)?;
        let Some(code) = v.code.filter(|x| !x.is_empty()) else {
            return Ok(Json(json!({"mfa_required":true})).into_response());
        };
        let now = step();
        let matched = (now - 1..=now + 1).find(|&n| {
            n > last.unwrap_or(-1)
                && bool::from(subtle::ConstantTimeEq::ct_eq(
                    otp(&secret, n).as_bytes(),
                    code.as_bytes(),
                ))
        });
        if let Some(n)=matched {
            sqlx::query("UPDATE user_mfa SET last_used_step=$2 WHERE user_id=$1").bind(id).bind(n).execute(&mut *tx).await?;
        } else if sqlx::query("UPDATE mfa_recovery_codes SET used_at=now() WHERE user_id=$1 AND code_hash=$2 AND used_at IS NULL").bind(id).bind(digest(&code)).execute(&mut *tx).await?.rows_affected()!=1 { return Err(denied()); }
    }
    let t = token();
    sqlx::query("INSERT INTO sessions(id,user_id,token_hash,csrf_hash,staff_authenticated,mfa_verified,expires_at) VALUES($1,$2,$3,$4,true,$5,now()+interval '8 hours')").bind(Uuid::new_v4()).bind(id).bind(digest(&t)).bind(digest(&token())).bind(mfa_verified).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'staff.login')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let secure = if std::env::var("COOKIE_SECURE").as_deref() == Ok("false") {
        ""
    } else {
        "; Secure"
    };
    Ok((
        [(
            "set-cookie",
            format!("ravan_session={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age=28800{secure}"),
        )],
        Json(json!({"ok":true})),
    )
        .into_response())
}
pub(super) async fn permission(db: &PgPool, h: &HeaderMap, p: &str) -> Result<Uuid> {
    sqlx::query_scalar("SELECT u.id FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.token_hash=$1 AND s.revoked_at IS NULL AND s.expires_at>now() AND s.staff_authenticated AND (s.mfa_verified OR NOT EXISTS(SELECT 1 FROM user_mfa mf WHERE mf.user_id=u.id AND mf.enabled_at IS NOT NULL)) AND u.status='active' AND u.email_verified_at IS NOT NULL AND EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id JOIN role_permissions rp ON rp.role_id=r.id JOIN permissions p ON p.id=rp.permission_id WHERE ur.user_id=u.id AND r.is_staff AND p.name=$2)").bind(digest(&cookie(h)?)).bind(p).fetch_optional(db).await?.ok_or_else(denied)
}
pub(super) async fn admin_me(
    State(db): State<PgPool>,
    h: HeaderMap,
) -> Result<Json<serde_json::Value>> {
    let id = permission(&db, &h, "admin.access").await?;
    let (email, name): (String, String) =
        sqlx::query_as("SELECT email,display_name FROM users WHERE id=$1")
            .bind(id)
            .fetch_one(&db)
            .await?;
    Ok(Json(json!({"email":email,"display_name":name})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc_totp() {
        assert_eq!(otp(b"12345678901234567890", 1), "287082");
        assert_eq!(base32(b"foo"), "MZXW6");
    }
}

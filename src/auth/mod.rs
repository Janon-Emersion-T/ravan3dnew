mod addresses;
mod cart;
mod catalog;
mod catalog_pricing;
mod checkout;
mod customize;
mod delivery;
mod discovery;
mod financial_activity;
mod finish;
mod finished_stock;
pub use finish::worker;
mod commercial_documents;
mod management;
mod manufacturing;
mod manufacturing_estimate;
mod membership;
mod notifications;
mod order_contribution;
mod order_expenses;
mod orders;
mod payments;
pub(crate) async fn bind_stripe_database(pool: &PgPool) -> std::io::Result<()> {
    payments::bind_stripe_database(pool)
        .await
        .map_err(|error| std::io::Error::other(error.1))
}
mod previews;
mod promotions;
pub(crate) use orders::worker as commerce_worker;
mod recovery;
mod service_pricing;
mod shared_expenses;
mod staff;
mod studio;
pub(crate) use studio::geometry::solid::{
    WORKER_ARG as STUDIO_SOLID_WORKER_ARG, worker as studio_solid_worker,
};
pub(crate) use studio::worker as studio_worker;
mod variants;
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
struct Error(StatusCode, &'static str);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("Auth database error: {e}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "Database error")
    }
}
fn bad() -> Error {
    Error(StatusCode::BAD_REQUEST, "Invalid input")
}
fn denied() -> Error {
    Error(
        StatusCode::UNAUTHORIZED,
        "Authentication required or invalid credentials",
    )
}
fn token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
fn digest(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}
fn origin(h: &HeaderMap) -> Result<()> {
    let expected = std::env::var("APP_URL").map_err(|_| bad())?;
    if h.get("origin").and_then(|v| v.to_str().ok()) == Some(expected.trim_end_matches('/')) {
        Ok(())
    } else {
        Err(Error(StatusCode::FORBIDDEN, "Invalid origin"))
    }
}
fn email(s: &str) -> Result<String> {
    let s = s.trim().to_lowercase();
    if s.len() > 254 || s.contains(['\r', '\n']) || s.parse::<lettre::Address>().is_err() {
        Err(bad())
    } else {
        Ok(s)
    }
}
async fn hash(p: String) -> Result<String> {
    if p.len() < 12 || p.len() > 128 {
        return Err(bad());
    }
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes()).map_err(|_| bad())?;
        Argon2::default()
            .hash_password(p.as_bytes(), &salt)
            .map(|v| v.to_string())
            .map_err(|_| bad())
    })
    .await
    .map_err(|_| bad())?
}
async fn verify(p: String, h: String) -> bool {
    if p.len() > 128 {
        return false;
    }
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&h)
            .map(|v| Argon2::default().verify_password(p.as_bytes(), &v).is_ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}
async fn limit(db: &PgPool, key: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    let d = digest(key);
    let lock = i64::from_be_bytes(d[..8].try_into().unwrap());
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock)
        .execute(&mut *tx)
        .await?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM login_attempts WHERE subject_hash=$1 AND attempted_at>now()-interval '15 minutes'").bind(&d).fetch_one(&mut *tx).await?;
    if n >= 5 {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Try again in 15 minutes",
        ));
    }
    sqlx::query("INSERT INTO login_attempts(subject_hash) VALUES($1)")
        .bind(d)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
async fn mail(to: &str, subject: &str, body: String) -> Result<()> {
    let env = |k| {
        std::env::var(k).map_err(|_| Error(StatusCode::SERVICE_UNAVAILABLE, "Email unavailable"))
    };
    let msg = Message::builder()
        .from(env("SMTP_FROM_EMAIL")?.parse().map_err(|_| bad())?)
        .to(to.parse().map_err(|_| bad())?)
        .subject(subject)
        .body(body)
        .map_err(|_| bad())?;
    let smtp = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&env("SMTP_HOST")?)
        .map_err(|_| bad())?
        .port(env("SMTP_PORT")?.parse().map_err(|_| bad())?)
        .credentials(Credentials::new(
            env("SMTP_USERNAME")?,
            env("SMTP_PASSWORD")?,
        ))
        .build();
    smtp.send(msg)
        .await
        .map_err(|_| Error(StatusCode::SERVICE_UNAVAILABLE, "Email delivery failed"))?;
    Ok(())
}
#[derive(Deserialize)]
struct Register {
    email: String,
    password: String,
    display_name: String,
}
async fn register(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Register>,
) -> Result<StatusCode> {
    origin(&h)?;
    let e = email(&v.email)?;
    limit(&db, &format!("register:{e}")).await?;
    let name = v.display_name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(bad());
    }
    let pw = hash(v.password).await?;
    let id = Uuid::new_v4();
    let t = token();
    let mut tx = db.begin().await?;
    let inserted=sqlx::query("INSERT INTO users(id,email,password_hash,display_name) VALUES($1,$2,$3,$4) ON CONFLICT(email) DO NOTHING").bind(id).bind(&e).bind(pw).bind(name).execute(&mut *tx).await?.rows_affected();
    if inserted == 0 {
        return Ok(StatusCode::ACCEPTED);
    }
    sqlx::query("INSERT INTO user_roles SELECT $1,id FROM roles WHERE name='Customer'")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO email_verification_tokens VALUES($1,$2,now()+interval '24 hours',NULL)",
    )
    .bind(digest(&t))
    .bind(id)
    .execute(&mut *tx)
    .await?;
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
    Ok(StatusCode::ACCEPTED)
}
#[derive(Deserialize)]
struct Token {
    token: String,
}
async fn confirm(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(v): Json<Token>,
) -> Result<StatusCode> {
    origin(&h)?;
    let n=sqlx::query("WITH consumed AS (UPDATE email_verification_tokens SET used_at=now() WHERE token_hash=$1 AND used_at IS NULL AND expires_at>now() RETURNING user_id) UPDATE users SET email_verified_at=now() FROM consumed WHERE users.id=consumed.user_id").bind(digest(&v.token)).execute(&db).await?.rows_affected();
    if n == 0 {
        return Err(bad());
    }
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
}
async fn login(State(db): State<PgPool>, h: HeaderMap, Json(v): Json<Login>) -> Result<Response> {
    origin(&h)?;
    let e = email(&v.email)?;
    limit(&db, &format!("login:{e}")).await?;
    let u:Option<(Uuid,String,bool)>=sqlx::query_as("SELECT id,password_hash,EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=users.id AND r.is_staff) FROM users WHERE email=$1 AND status='active' AND email_verified_at IS NOT NULL").bind(e).fetch_optional(&db).await?;
    let (id, pw, staff) = u.ok_or_else(denied)?;
    if !verify(v.password, pw).await {
        return Err(denied());
    }
    if staff {
        return Err(Error(StatusCode::FORBIDDEN, "Use the staff login page"));
    }
    let t = token();
    sqlx::query("INSERT INTO sessions(id,user_id,token_hash,csrf_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '12 hours')").bind(Uuid::new_v4()).bind(id).bind(digest(&t)).bind(digest(&token())).execute(&db).await?;
    let secure = if std::env::var("COOKIE_SECURE").as_deref() == Ok("false") {
        ""
    } else {
        "; Secure"
    };
    Ok((
        [(
            "set-cookie",
            format!("ravan_session={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200{secure}"),
        )],
        Json(json!({"ok":true})),
    )
        .into_response())
}
fn cookie(h: &HeaderMap) -> Result<String> {
    h.get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.split(';')
                .find_map(|p| p.trim().strip_prefix("ravan_session="))
        })
        .filter(|v| v.len() == 64)
        .map(str::to_owned)
        .ok_or_else(denied)
}
async fn customer(db: &PgPool, h: &HeaderMap) -> Result<(Uuid, String, String)> {
    sqlx::query_as("SELECT u.id,u.email,u.display_name FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.token_hash=$1 AND s.revoked_at IS NULL AND s.expires_at>now() AND u.status='active' AND u.email_verified_at IS NOT NULL AND NOT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE ur.user_id=u.id AND r.is_staff)").bind(digest(&cookie(h)?)).fetch_optional(db).await?.ok_or_else(denied)
}
async fn me(State(db): State<PgPool>, h: HeaderMap) -> Result<Json<serde_json::Value>> {
    let (id, email, name) = customer(&db, &h).await?;
    Ok(Json(json!({"id":id,"email":email,"display_name":name})))
}
async fn logout(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    origin(&h)?;
    if let Ok(t) = cookie(&h) {
        sqlx::query("UPDATE sessions SET revoked_at=now() WHERE token_hash=$1")
            .bind(digest(&t))
            .execute(&db)
            .await?;
    }
    Ok((
        [(
            "set-cookie",
            "ravan_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response())
}
pub fn routes(db: PgPool) -> Router {
    Router::new()
        .merge(catalog::routes())
        .merge(finished_stock::routes())
        .merge(catalog_pricing::routes())
        .merge(discovery::routes())
        .merge(variants::routes())
        .merge(cart::routes())
        .merge(checkout::routes())
        .merge(addresses::routes())
        .merge(delivery::routes())
        .merge(customize::routes())
        .merge(previews::routes())
        .merge(studio::routes(db.clone()))
        .merge(orders::routes())
        .merge(order_expenses::routes())
        .merge(shared_expenses::routes())
        .merge(order_contribution::routes())
        .merge(financial_activity::routes())
        .merge(commercial_documents::routes())
        .merge(notifications::routes())
        .merge(membership::routes())
        .merge(manufacturing::routes())
        .merge(promotions::routes())
        .merge(payments::routes())
        .route("/api/admin/roles/{id}/edit", post(finish::edit_role))
        .route("/api/admin/roles/{id}/delete", post(finish::delete_role))
        .route(
            "/api/admin/users/{id}/roles",
            get(finish::assigned_roles).post(finish::assign_roles),
        )
        .route("/api/auth/password", post(finish::password))
        .route("/api/auth/revoke-all", post(finish::revoke_all))
        .route(
            "/api/admin/roles",
            get(finish::roles).post(finish::role_create),
        )
        .route("/api/admin/invite", post(finish::invite))
        .route("/api/auth/invite", post(finish::accept))
        .route("/api/auth/sessions", get(management::sessions))
        .route("/api/auth/sessions/{id}/revoke", post(management::revoke))
        .route("/api/admin/users", get(management::users))
        .route("/api/admin/users/{id}/status", post(management::status))
        .route("/api/admin/audit", get(management::audit))
        .route("/api/auth/staff/login", post(staff::login_staff))
        .route("/api/admin/me", get(staff::admin_me))
        .route("/api/auth/forgot", post(recovery::forgot))
        .route("/api/auth/reset", post(recovery::reset))
        .route("/api/auth/resend", post(recovery::resend))
        .route("/api/auth/register", post(register))
        .route("/api/auth/verify", post(confirm))
        .route("/api/auth/login", post(login))
        .route("/api/auth/me", get(me))
        .route("/api/auth/logout", post(logout))
        .with_state(db)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens() {
        assert_ne!(token(), token());
        assert_eq!(digest("test").len(), 32);
    }
    #[tokio::test]
    async fn passwords() {
        let h = hash("a strong password".into()).await.unwrap();
        assert!(verify("a strong password".into(), h.clone()).await);
        assert!(!verify("wrong".into(), h).await);
    }
}

pub async fn bootstrap(db: &PgPool) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let e = email(&std::env::var("RAVAN_BOOTSTRAP_EMAIL")?).map_err(|_| "Invalid email")?;
    let pw = hash(std::env::var("RAVAN_BOOTSTRAP_PASSWORD")?)
        .await
        .map_err(|_| "Invalid password")?;
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(826031)")
        .execute(&mut *tx)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id=ur.role_id WHERE r.name='Super Admin')").fetch_one(&mut *tx).await?;
    if exists {
        return Err("Super Admin already exists; bootstrap refused".into());
    }
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,password_hash,display_name,email_verified_at) VALUES($1,$2,$3,'Super Admin',now())").bind(id).bind(e).bind(pw).execute(&mut *tx).await?;
    let n = sqlx::query(
        "INSERT INTO user_roles(user_id,role_id) SELECT $1,id FROM roles WHERE name='Super Admin'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n != 1 {
        return Err("Super Admin role missing".into());
    }
    sqlx::query("INSERT INTO auth_audit_logs(user_id,event) VALUES($1,'superadmin.bootstrap')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    println!("PASS: Super Admin created. Enroll MFA at /admin/login/.");
    Ok(())
}

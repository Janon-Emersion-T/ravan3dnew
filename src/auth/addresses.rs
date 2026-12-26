use super::*;
use axum::{extract::Path, routing::put};
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Deserialize, FromRow, Serialize)]
pub(super) struct Address {
    pub label: String,
    pub recipient: String,
    pub line1: String,
    #[serde(default)]
    pub line2: String,
    pub city: String,
    pub province: String,
    pub postal_code: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub is_default: bool,
}

pub(super) fn province(value: &str) -> bool {
    matches!(
        value,
        "AB" | "BC" | "MB" | "NB" | "NL" | "NS" | "NT" | "NU" | "ON" | "PE" | "QC" | "SK" | "YT"
    )
}

pub(super) fn postal(value: &str, province: &str) -> Result<String> {
    let text = value.trim().to_ascii_uppercase();
    let compact = match text.as_bytes() {
        [a, b, c, b' ', d, e, f] => [*a, *b, *c, *d, *e, *f],
        [a, b, c, d, e, f] => [*a, *b, *c, *d, *e, *f],
        _ => return Err(bad()),
    };
    let [a, b, c, d, e, f] = compact;
    let letter = |v| b"ABCEGHJKLMNPRSTVWXYZ".contains(&v);
    let area: &[u8] = match province {
        "AB" => b"T",
        "BC" => b"V",
        "MB" => b"R",
        "NB" => b"E",
        "NL" => b"A",
        "NS" => b"B",
        "NT" | "NU" => b"X",
        "ON" => b"KLMNP",
        "PE" => b"C",
        "QC" => b"GHJ",
        "SK" => b"S",
        "YT" => b"Y",
        _ => return Err(bad()),
    };
    if !area.contains(&a)
        || !letter(c)
        || !letter(e)
        || !b.is_ascii_digit()
        || !d.is_ascii_digit()
        || !f.is_ascii_digit()
    {
        return Err(bad());
    }
    Ok(format!(
        "{}{}{} {}{}{}",
        a as char, b as char, c as char, d as char, e as char, f as char
    ))
}

pub(super) fn clean(input: &str, max: usize, empty: bool) -> Result<String> {
    let input = input.trim();
    if input.len() > max || (!empty && input.is_empty()) || input.chars().any(char::is_control) {
        return Err(bad());
    }
    Ok(input.to_owned())
}

impl Address {
    fn normalize(self) -> Result<Self> {
        let province = self.province.trim().to_ascii_uppercase();
        Ok(Self {
            postal_code: postal(&self.postal_code, &province)?,
            province,
            label: clean(&self.label, 60, false)?,
            recipient: clean(&self.recipient, 120, false)?,
            line1: clean(&self.line1, 160, false)?,
            line2: clean(&self.line2, 160, true)?,
            city: clean(&self.city, 100, false)?,
            notes: clean(&self.notes, 240, true)?,
            is_default: self.is_default,
        })
    }
}

pub(super) async fn address(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Address> {
    sqlx::query_as(
        "SELECT label,recipient,line1,line2,city,province::text,postal_code,notes,is_default
        FROM customer_addresses WHERE user_id=$1 AND id=$2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(delivery::MISSING)
}

async fn list(State(db): State<PgPool>, h: HeaderMap) -> Result<Response> {
    let user = customer(&db, &h).await?.0;
    let rows:String=sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(a)-'user_id' ORDER BY is_default DESC,label,id),'[]')::text
         FROM customer_addresses a WHERE user_id=$1").bind(user).fetch_one(&db).await?;
    Ok(delivery::private(delivery::decode(&rows)?))
}

async fn save(db: &PgPool, user: Uuid, id: Option<Uuid>, data: Address) -> Result<Uuid> {
    let address = data.normalize()?;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let id = if let Some(id) = id {
        self::address(&mut tx, user, id).await?;
        id
    } else {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM customer_addresses WHERE user_id=$1")
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
        if count >= 20 {
            return Err(delivery::CONFLICT);
        }
        Uuid::new_v4()
    };
    if address.is_default {
        sqlx::query(
            "UPDATE customer_addresses SET is_default=false WHERE user_id=$1 AND is_default",
        )
        .bind(user)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("INSERT INTO customer_addresses(id,user_id,label,recipient,line1,line2,city,province,postal_code,notes,is_default)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
        ON CONFLICT(id) DO UPDATE SET label=excluded.label,recipient=excluded.recipient,line1=excluded.line1,
        line2=excluded.line2,city=excluded.city,province=excluded.province,postal_code=excluded.postal_code,
        notes=excluded.notes,is_default=excluded.is_default")
        .bind(id).bind(user).bind(address.label).bind(address.recipient).bind(address.line1).bind(address.line2)
        .bind(address.city).bind(address.province).bind(address.postal_code).bind(address.notes).bind(address.is_default)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(id)
}

async fn create(
    State(db): State<PgPool>,
    h: HeaderMap,
    Json(data): Json<Address>,
) -> Result<Response> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    Ok(delivery::private(
        json!({"id":save(&db,user,None,data).await?}),
    ))
}

async fn update(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(data): Json<Address>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    save(&db, user, Some(id), data).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    State(db): State<PgPool>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode> {
    origin(&h)?;
    let user = customer(&db, &h).await?.0;
    let mut tx = db.begin().await?;
    cart::lock_account(&mut tx, user).await?;
    let changed = sqlx::query("DELETE FROM customer_addresses WHERE id=$1 AND user_id=$2")
        .bind(id)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(delivery::MISSING);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<PgPool> {
    Router::new()
        .route("/api/account/addresses", get(list).post(create))
        .route("/api/account/addresses/{id}", put(update).delete(remove))
}

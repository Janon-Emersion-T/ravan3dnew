use super::*;
use axum::http::HeaderMap;
use reqwest::{Client, Url};
use ring::hmac;
use serde::Deserialize;
use std::{sync::LazyLock, time::Duration};

const VERSION: &str = "2026-12-16.endive";
static CLIENT: LazyLock<std::result::Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
});

pub(super) struct Stripe {
    key: String,
    base: &'static str,
}

#[derive(Deserialize)]
pub(super) struct Session {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub payment_status: String,
    pub amount_total: i64,
    pub currency: String,
    pub client_reference_id: String,
    pub metadata: Metadata,
    pub livemode: bool,
    pub expires_at: i64,
    pub payment_intent: Option<String>,
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    pub payable: Uuid,
    pub customer: Uuid,
    pub price_version: Uuid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Test,
    Live,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Live => "live",
        }
    }

    fn live(self) -> bool {
        self == Self::Live
    }

    fn accepts_key(self, value: &str) -> bool {
        ["sk", "rk"].into_iter().any(|kind| {
            value
                .strip_prefix(&format!("{kind}_{}_", self.name()))
                .is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
                })
        })
    }
}

struct Credentials {
    mode: Mode,
    api_key: Option<String>,
    signing_key: String,
}

static CREDENTIALS: LazyLock<Option<Credentials>> = LazyLock::new(|| {
    credentials(|name| std::env::var_os(name).map(|value| value.into_string().unwrap_or_default()))
});

fn credentials(read: impl Fn(&str) -> Option<String>) -> Option<Credentials> {
    let mode = match read("RAVAN_STRIPE_MODE").as_deref() {
        None | Some("test") => Mode::Test,
        Some("live") => Mode::Live,
        _ => return None,
    };
    let api_key;
    let signing_key;
    match mode {
        Mode::Test => {
            if read("RAVAN_STRIPE_LIVE_KEY").is_some()
                || read("RAVAN_STRIPE_LIVE_WEBHOOK_SECRET").is_some()
            {
                return None;
            }
            api_key = read("RAVAN_STRIPE_TEST_KEY");
            if api_key.is_some()
                && read("RAVAN_STRIPE_ISOLATED_TEST_DATA").as_deref() != Some("true")
            {
                return None;
            }
            signing_key = match (
                read("RAVAN_STRIPE_TEST_WEBHOOK_SECRET"),
                read("RAVAN_STRIPE_WEBHOOK_SECRET"),
            ) {
                (Some(secret), None) | (None, Some(secret)) => secret,
                _ => return None,
            };
        }
        Mode::Live => {
            if [
                "RAVAN_STRIPE_TEST_KEY",
                "RAVAN_STRIPE_TEST_WEBHOOK_SECRET",
                "RAVAN_STRIPE_WEBHOOK_SECRET",
                "RAVAN_STRIPE_ISOLATED_TEST_DATA",
            ]
            .into_iter()
            .any(|name| read(name).is_some())
            {
                return None;
            }
            api_key = Some(read("RAVAN_STRIPE_LIVE_KEY")?);
            signing_key = read("RAVAN_STRIPE_LIVE_WEBHOOK_SECRET")?;
        }
    }
    (api_key.as_deref().is_none_or(|key| mode.accepts_key(key))
        && signing_key.strip_prefix("whsec_").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        }))
    .then_some(Credentials {
        mode,
        api_key,
        signing_key,
    })
}

fn mode() -> Mode {
    CREDENTIALS
        .as_ref()
        .map_or(Mode::Test, |config| config.mode)
}

pub(in crate::auth) fn livemode() -> bool {
    mode().live()
}

pub(super) fn session_id(value: &str) -> bool {
    session_id_for_mode(value, mode())
}

fn session_id_for_mode(value: &str, mode: Mode) -> bool {
    value
        .strip_prefix(if mode.live() { "cs_live_" } else { "cs_test_" })
        .is_some_and(|id| {
            !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

pub(crate) async fn bind_database(pool: &PgPool) -> Result<()> {
    let Some(config) = CREDENTIALS.as_ref() else {
        if std::env::var_os("RAVAN_STRIPE_MODE").is_some() {
            return Err(OFFLINE);
        }
        return Ok(());
    };
    claim_database_mode(pool, config.mode).await
}

async fn claim_database_mode(pool: &PgPool, mode: Mode) -> Result<()> {
    let result = sqlx::query(
        "UPDATE payment_settings SET stripe_mode=$1
         WHERE stripe_mode IS NULL OR stripe_mode=$1",
    )
    .bind(mode.name())
    .execute(pool)
    .await?;
    if result.rows_affected() != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "Stripe mode does not match this database",
        ));
    }
    Ok(())
}

pub(super) fn intent_id(value: &str) -> bool {
    value.strip_prefix("pi_").is_some_and(|id| {
        !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

impl Stripe {
    pub fn configured() -> Option<Self> {
        Some(Self {
            key: CREDENTIALS.as_ref()?.api_key.clone()?,
            base: "https://api.stripe.com/v1",
        })
    }

    pub(super) fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let client = CLIENT.as_ref().map_err(|_| GATEWAY)?;
        Ok(client
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.key)
            .header("Stripe-Version", VERSION))
    }

    pub async fn create(&self, p: &Payable) -> Result<Session> {
        let return_url = format!("{}/shop/?order={}", p.return_url, p.order_id);
        let body = {
            let mut url = Url::parse("https://api.stripe.com").map_err(|_| GATEWAY)?;
            let mut form = url.query_pairs_mut();
            form.append_pair("mode", "payment")
                .append_pair("payment_method_types[0]", "card")
                .append_pair("adaptive_pricing[enabled]", "false")
                .append_pair("client_reference_id", &p.id.to_string())
                .append_pair("metadata[payable]", &p.id.to_string())
                .append_pair("metadata[customer]", &p.user_id.to_string())
                .append_pair("metadata[price_version]", &p.price_version.to_string())
                .append_pair("line_items[0][quantity]", "1")
                .append_pair("line_items[0][price_data][currency]", "cad")
                .append_pair(
                    "line_items[0][price_data][unit_amount]",
                    &p.total_cents.to_string(),
                )
                .append_pair(
                    "line_items[0][price_data][product_data][name]",
                    "Ravan3D order",
                )
                .append_pair("expires_at", &p.expires_at.timestamp().to_string())
                .append_pair("success_url", &return_url)
                .append_pair("cancel_url", &return_url);
            drop(form);
            url.query().unwrap_or_default().to_owned()
        };
        decode(
            self.request(reqwest::Method::POST, "/checkout/sessions")?
                .header("Idempotency-Key", format!("ravan-payable-{}", p.id))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body),
        )
        .await
    }

    pub async fn retrieve(&self, id: &str) -> Result<Session> {
        if !session_id(id) {
            return Err(bad());
        }
        decode(self.request(reqwest::Method::GET, &format!("/checkout/sessions/{id}"))?).await
    }

    pub async fn expire(&self, id: &str) -> Result<Session> {
        if !session_id(id) {
            return Err(bad());
        }
        let response = decode(self.request(
            reqwest::Method::POST,
            &format!("/checkout/sessions/{id}/expire"),
        )?)
        .await;
        // Completion may win the race with cancellation.
        match response {
            Ok(session) => Ok(session),
            Err(_) => self.retrieve(id).await,
        }
    }

    pub async fn refund(
        &self,
        refund: &refunds::Refund,
        intent: &str,
    ) -> Result<refunds::RemoteRefund> {
        if !intent_id(intent) {
            return Err(GATEWAY);
        }
        let body = format!(
            "payment_intent={intent}&amount={}&metadata%5Bravan_refund%5D={}",
            refund.amount_cents, refund.id
        );
        decode(
            self.request(reqwest::Method::POST, "/refunds")?
                .header("Idempotency-Key", format!("ravan-refund-{}", refund.id))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body),
        )
        .await
    }

    pub async fn retrieve_refund(&self, id: &str) -> Result<refunds::RemoteRefund> {
        if !refunds::refund_id(id) {
            return Err(bad());
        }
        decode(self.request(reqwest::Method::GET, &format!("/refunds/{id}"))?).await
    }

    pub async fn connection(&self) -> Result<()> {
        let balance: serde_json::Value =
            decode(self.request(reqwest::Method::GET, "/balance")?).await?;
        if balance["livemode"] != livemode() {
            return Err(GATEWAY);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn fixture(base: &'static str) -> Self {
        Self {
            key: "sk_test_fixture".into(),
            base,
        }
    }
}

pub(super) async fn decode<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T> {
    let response = request
        .send()
        .await
        .map_err(|_| GATEWAY)?
        .error_for_status()
        .map_err(|_| GATEWAY)?;
    let mut body = Vec::new();
    let mut response = response;
    while let Some(chunk) = response.chunk().await.map_err(|_| GATEWAY)? {
        if body.len() + chunk.len() > 256 * 1024 {
            return Err(GATEWAY);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| GATEWAY)
}

pub(super) fn checkout_url(session: &Session) -> Option<&str> {
    let raw = session.url.as_deref()?;
    if raw.len() > 4096 {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("checkout.stripe.com")
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == format!("/c/pay/{}", session.id))
    .then_some(raw)
}

pub(super) fn signing_key() -> Option<&'static str> {
    Some(&CREDENTIALS.as_ref()?.signing_key)
}

pub(super) fn verify(h: &HeaderMap, body: &[u8], secret: &str, now: i64) -> Result<()> {
    let header = h
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(bad)?;
    let parts: Vec<_> = header
        .split(',')
        .filter_map(|part| part.trim().split_once('='))
        .collect();
    let mut times = parts.iter().filter(|(name, _)| *name == "t");
    let timestamp = times.next().ok_or_else(bad)?.1;
    if times.next().is_some() || timestamp.parse::<i64>().map_err(|_| bad())?.abs_diff(now) > 300 {
        return Err(bad());
    }
    let mut message = Vec::with_capacity(timestamp.len() + 1 + body.len());
    message.extend_from_slice(timestamp.as_bytes());
    message.push(b'.');
    message.extend_from_slice(body);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    for (_, signature) in parts.into_iter().filter(|(name, _)| *name == "v1") {
        if signature.len() != 64 {
            continue;
        }
        let mut bytes = [0u8; 32];
        let valid = bytes
            .iter_mut()
            .zip(signature.as_bytes().as_chunks::<2>().0)
            .all(|(byte, pair)| {
                let Some(high) = char::from(pair[0]).to_digit(16) else {
                    return false;
                };
                let Some(low) = char::from(pair[1]).to_digit(16) else {
                    return false;
                };
                *byte = (high * 16 + low) as u8;
                true
            });
        if valid && hmac::verify(&key, &message, &bytes).is_ok() {
            return Ok(());
        }
    }
    Err(bad())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn credentials_and_checkout_ids_are_mode_scoped() {
        let mut settings = BTreeMap::from([
            ("RAVAN_STRIPE_MODE", "live"),
            ("RAVAN_STRIPE_LIVE_KEY", "rk_live_Fixture"),
            ("RAVAN_STRIPE_LIVE_WEBHOOK_SECRET", "whsec_LiveFixture"),
        ]);
        let load = |settings: &BTreeMap<&str, &str>| {
            credentials(|name| settings.get(name).map(ToString::to_string))
        };
        assert_eq!(load(&settings).unwrap().mode, Mode::Live);
        settings.insert("RAVAN_STRIPE_LIVE_KEY", "sk_test_Fixture");
        assert!(load(&settings).is_none());
        settings.insert("RAVAN_STRIPE_LIVE_KEY", "sk_live_Fixture");
        settings.insert("RAVAN_STRIPE_WEBHOOK_SECRET", "whsec_TestFixture");
        assert!(load(&settings).is_none());
        settings.remove("RAVAN_STRIPE_LIVE_WEBHOOK_SECRET");
        settings.remove("RAVAN_STRIPE_LIVE_KEY");
        settings.insert("RAVAN_STRIPE_MODE", "test");
        assert!(load(&settings).unwrap().api_key.is_none());
        settings.insert("RAVAN_STRIPE_TEST_KEY", "sk_test_Fixture");
        assert!(load(&settings).is_none());
        settings.insert("RAVAN_STRIPE_ISOLATED_TEST_DATA", "true");
        assert_eq!(load(&settings).unwrap().mode, Mode::Test);
        settings.insert("RAVAN_STRIPE_TEST_KEY", "sk_live_Fixture");
        assert!(load(&settings).is_none());
        assert!(session_id_for_mode("cs_live_Fixture", Mode::Live));
        assert!(!session_id_for_mode("cs_test_Fixture", Mode::Live));
        assert!(session_id_for_mode("cs_test_Fixture", Mode::Test));
        assert!(!session_id_for_mode("cs_live_Fixture", Mode::Test));
    }

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires disposable PostgreSQL"]
    async fn database_binding_prevents_mode_switches(pool: PgPool) {
        let (test, live) = tokio::join!(
            claim_database_mode(&pool, Mode::Test),
            claim_database_mode(&pool, Mode::Live),
        );
        assert_ne!(test.is_ok(), live.is_ok());
        let mode = if test.is_ok() { Mode::Test } else { Mode::Live };
        assert!(claim_database_mode(&pool, mode).await.is_ok());
        let enabled: bool = sqlx::query_scalar("SELECT stripe_enabled FROM payment_settings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!enabled);
    }
}

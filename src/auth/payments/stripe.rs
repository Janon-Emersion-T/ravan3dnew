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

pub(super) fn session_id(value: &str) -> bool {
    value.strip_prefix("cs_test_").is_some_and(|id| {
        !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

pub(super) fn intent_id(value: &str) -> bool {
    value.strip_prefix("pi_").is_some_and(|id| {
        !id.is_empty() && id.len() <= 180 && id.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

impl Stripe {
    pub fn configured() -> Option<Self> {
        if std::env::var("RAVAN_STRIPE_ISOLATED_TEST_DATA").as_deref() != Ok("true") {
            return None;
        }
        let key = std::env::var("RAVAN_STRIPE_TEST_KEY").ok()?;
        if !key.starts_with("sk_test_") && !key.starts_with("rk_test_") {
            return None;
        }
        Some(Self {
            key,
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
        if balance["livemode"] != false {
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

pub(super) fn signing_key() -> Option<String> {
    std::env::var("RAVAN_STRIPE_WEBHOOK_SECRET")
        .ok()
        .filter(|v| v.starts_with("whsec_") && v.len() > 6)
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

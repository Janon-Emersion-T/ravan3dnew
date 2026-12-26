use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};

fn key() -> Result<aead::LessSafeKey> {
    let raw = std::env::var("STUDIO_MASTER_KEY").map_err(|_| UNAVAILABLE)?;
    let bytes = STANDARD.decode(raw.trim()).map_err(|_| UNAVAILABLE)?;
    aead::UnboundKey::new(&aead::AES_256_GCM, &bytes)
        .map(aead::LessSafeKey::new)
        .map_err(|_| UNAVAILABLE)
}

pub(super) fn configured() -> bool {
    key().is_ok()
}

pub(super) fn seal(provider: &str, plaintext: &str) -> Result<([u8; 12], Vec<u8>)> {
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| UNAVAILABLE)?;
    let mut ciphertext = plaintext.as_bytes().to_vec();
    key()?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(provider),
            &mut ciphertext,
        )
        .map_err(|_| UNAVAILABLE)?;
    Ok((nonce, ciphertext))
}

pub(super) async fn load(db: &PgPool, provider: &str, version: i64) -> Result<String> {
    let (nonce, mut sealed): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT nonce,sealed FROM studio_credentials WHERE provider=$1 AND version=$2",
    )
    .bind(provider)
    .bind(version)
    .fetch_optional(db)
    .await?
    .ok_or(UNAVAILABLE)?;
    let nonce = aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| UNAVAILABLE)?;
    let plaintext = key()?
        .open_in_place(nonce, aead::Aad::from(provider), &mut sealed)
        .map_err(|_| UNAVAILABLE)?;
    String::from_utf8(plaintext.to_vec()).map_err(|_| UNAVAILABLE)
}

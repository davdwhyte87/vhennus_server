//! Foundation admin key slots and signing helpers.
//!
//! The same four public keys are hard-coded into every VhennCoin node. Fill the
//! slots below with the production SEC1 hex public keys. For local testing the
//! keys can be supplied through environment variables:
//!
//! ```text
//! FOUNDATION_PUBLIC_KEY_1..4
//! FOUNDATION_PRIVATE_KEY_1..4
//! ```
//!
//! Built-in test keys are only active when `APP_ENV` is `test`, `dev`,
//! `development` or `local`. Any other environment must provide all four
//! public/private keys through the environment (or replace the constants).

use k256::ecdsa::signature::{Signer, Verifier};
use k256::ecdsa::{Signature, SigningKey, VerifyingKey};

use crate::shared::error::AppError;

/// Four hard-coded Foundation admin public-key slots.
///
/// These are the test-network keys for the current build. Replace them with the
/// production Foundation public keys before shipping a public network; the
/// matching private keys below must also be replaced/removed.
pub const FOUNDATION_PUBLIC_KEYS: [&str; 4] = [
    "03bf9ad39f75acb502f714c122ec59a46ef2eebc4e82dd759a16abf78a5a0a9919",
    "03c74bc8ea29c5e1f0bad38a0fb1892fe2b0693d3e978eda6f71f2fbb1c485f469",
    "02634d6673eaf0f42a98c433d7a09e116ff45679ab1b1a1dd75ec6921a60bce413",
    "02d7e85a1ce581dfd93e28a310b56f765ef72ced096eefc5138b01316d83ce7411",
];

/// Test-network private keys for the four slots above.
///
/// These are deliberately public test credentials so every node and the
/// Foundation server can be exercised locally. They are **never** used when
/// `APP_ENV=prod`; production must supply private keys through
/// `FOUNDATION_PRIVATE_KEY_1..4` (or an HSM-backed signer).
pub const FOUNDATION_TEST_PRIVATE_KEYS: [&str; 4] = [
    "0d1735ddefb8d35c4e25f50a8712008bebe23a85fdd595cb1060fb8195f27bc7",
    "cc855746f86f79271dfaa153193d0a1b113e7482a051b8c358fbaa36d67dc242",
    "f98a6773de1bd69c914d5dd28040b32d82b80e11112b459467b963bd10639729",
    "74b2d64e104cd0572e08cd110c45eef6acc8ed16052f4059dd6226ce5d1bc029",
];

/// Resolve the configured Foundation public keys.
///
/// Built-in test keys are only used when `APP_ENV` explicitly selects a local
/// environment (`test`, `dev`, `development` or `local`). Production-like
/// environments must supply `FOUNDATION_PUBLIC_KEY_1..4` (or replace the
/// constants above).
pub fn public_keys() -> Vec<String> {
    let test_keys = allows_test_keys();
    (1..=4)
        .filter_map(|index| {
            std::env::var(format!("FOUNDATION_PUBLIC_KEY_{index}"))
                .ok()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    if test_keys {
                        Some(FOUNDATION_PUBLIC_KEYS[index - 1].to_string())
                    } else {
                        None
                    }
                })
        })
        .filter(|value| !value.trim().is_empty())
        .collect()
}

/// True only when `APP_ENV` explicitly selects a local/test environment.
///
/// Test key material is never loaded when this returns false.
pub fn allows_test_keys() -> bool {
    std::env::var("APP_ENV")
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "test" | "dev" | "development" | "local"
            )
        })
        .unwrap_or(false)
}

/// Resolve the configured Foundation private keys (test/admin signing only).
///
/// Environment variables take precedence. In an explicit local environment the
/// built-in test keys fill any slot that is not overridden.
pub fn private_keys() -> Vec<String> {
    let test_keys = allows_test_keys();
    (1..=4)
        .filter_map(|index| {
            std::env::var(format!("FOUNDATION_PRIVATE_KEY_{index}"))
                .ok()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    if test_keys {
                        Some(FOUNDATION_TEST_PRIVATE_KEYS[index - 1].to_string())
                    } else {
                        None
                    }
                })
        })
        .collect()
}

/// Parse the trusted Foundation public keys.
pub fn parsed_public_keys() -> Result<Vec<VerifyingKey>, AppError> {
    let mut keys = Vec::new();
    for raw in public_keys() {
        let bytes = hex::decode(raw.trim()).map_err(|err| {
            AppError::BadRequestError(format!("invalid foundation public key: {err}"))
        })?;
        let key = VerifyingKey::from_sec1_bytes(&bytes).map_err(|err| {
            AppError::BadRequestError(format!("invalid foundation public key: {err}"))
        })?;
        keys.push(key);
    }
    Ok(keys)
}

/// Verify a signature produced by any trusted Foundation key.
pub fn verify_foundation_signature(
    payload: &[u8],
    signature_hex: &str,
) -> Result<VerifyingKey, AppError> {
    let signature = hex::decode(signature_hex.trim()).map_err(|err| {
        AppError::BadRequestError(format!("invalid certificate signature: {err}"))
    })?;
    let signature = Signature::from_slice(&signature).map_err(|err| {
        AppError::BadRequestError(format!("invalid certificate signature: {err}"))
    })?;

    let keys = parsed_public_keys()?;
    if keys.is_empty() {
        return Err(AppError::BadRequestError(
            "no foundation public keys are configured".to_string(),
        ));
    }

    for key in keys {
        if key.verify(payload, &signature).is_ok() {
            return Ok(key);
        }
    }
    Err(AppError::BadRequestError(
        "signature was not produced by a foundation key".to_string(),
    ))
}

/// Public key (compressed SEC1 hex) of the first configured Foundation private
/// key. Revocation payloads include the signer key, so it must be known before
/// the signature is produced.
pub fn primary_public_key() -> Result<String, AppError> {
    let private_hex = private_keys().into_iter().next().ok_or_else(|| {
        AppError::BadRequestError(
            "no foundation private key is configured; cannot sign revocation".to_string(),
        )
    })?;
    let bytes = hex::decode(private_hex.trim()).map_err(|err| {
        AppError::BadRequestError(format!("invalid foundation private key: {err}"))
    })?;
    let signing_key = SigningKey::from_slice(&bytes).map_err(|err| {
        AppError::BadRequestError(format!("invalid foundation private key: {err}"))
    })?;
    Ok(hex::encode(
        signing_key
            .verifying_key()
            .to_encoded_point(true)
            .as_bytes(),
    ))
}

/// Sign `payload` with the first configured Foundation private key.
///
/// Returns `(signer_public_key_hex, signature_hex)`.
pub fn sign_with_foundation(payload: &[u8]) -> Result<(String, String), AppError> {
    let private_hex = private_keys().into_iter().next().ok_or_else(|| {
        AppError::BadRequestError(
            "no foundation private key is configured; cannot sign revocation".to_string(),
        )
    })?;
    let bytes = hex::decode(private_hex.trim()).map_err(|err| {
        AppError::BadRequestError(format!("invalid foundation private key: {err}"))
    })?;
    let signing_key = SigningKey::from_slice(&bytes).map_err(|err| {
        AppError::BadRequestError(format!("invalid foundation private key: {err}"))
    })?;
    let signature: Signature = signing_key.sign(payload);
    let public = hex::encode(
        signing_key
            .verifying_key()
            .to_encoded_point(true)
            .as_bytes(),
    );
    Ok((public, hex::encode(signature.to_bytes())))
}

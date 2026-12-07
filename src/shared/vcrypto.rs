use bigdecimal::BigDecimal;
use k256::ecdsa::signature::DigestSigner;
use k256::ecdsa::{Signature, SigningKey};
use k256::{FieldBytes, SecretKey};
use serde_derive::{Deserialize, Serialize};
use sha2::digest::generic_array::GenericArray;
use sha2::{Digest, Sha256};
use validator::Validate;

use crate::shared::error::AppError;

#[derive(Debug, Serialize, Deserialize, Validate)]
pub struct TransferReq {
    #[validate(length(min = 1))]
    pub sender: String,
    pub receiver: String,
    pub amount: BigDecimal,
    pub transaction_id: String,
    pub sender_password: String,
}

#[derive(Debug, Serialize, Deserialize, Validate)]
pub struct BVerifyWallet {
    #[validate(length(min = 1))]
    pub address: String,
    pub message: String,
    pub signature: String,
}
#[derive(Debug, Serialize, Deserialize, Validate, Clone)]
pub struct BRequest<T> {
    #[validate(length(min = 1))]
    pub action: String,
    pub data: T,
}

#[derive(Debug, Serialize, Deserialize, Validate, Clone)]
pub struct BTransfer {
    pub sender: String,
    pub receiver: String,
    pub amount: String,
    pub timestamp: u64,
    pub id: String,
    pub signature: String,
}

pub fn get_transaction_hash(tx: BTransfer) -> String {
    let mut hasher = Sha256::new();

    // Convert everything to bytes and hash
    hasher.update(tx.timestamp.to_be_bytes());
    hasher.update(tx.sender.as_bytes());
    hasher.update(tx.receiver.as_bytes());
    hasher.update(tx.amount.as_bytes());

    // Finalize and convert to hex string
    let result = hasher.finalize();
    hex::encode(result)
}

pub fn sign_transaction(
    sender: &str,
    receiver: &str,
    amount: &str,
    timestamp: u64,
    id: &str,
    private_key_hex: String,
) -> Result<String, AppError> {
    let tx_data = format!("{sender}{receiver}{amount}{timestamp}{id}");
    log::debug!("🔏 tx_data to sign: {}", tx_data);
    log::debug!("raw hex: {}", hex::encode(tx_data.as_bytes()));

    // decode hex → Vec<u8>
    let priv_vec = hex::decode(private_key_hex).map_err(|e| AppError::SignTransactionError)?;

    // try to turn it into exactly 32 bytes
    let priv_bytes: FieldBytes = GenericArray::clone_from_slice(&priv_vec);

    let signing_key =
        SigningKey::from_bytes(&priv_bytes).map_err(|e| AppError::SignTransactionError)?;

    let signature: Signature =
        signing_key.sign_digest(Sha256::new().chain_update(tx_data.as_bytes()));
    let sig_bytes = signature.to_bytes();
    Ok(hex::encode(sig_bytes.as_slice()))
}

pub fn generate_compressed_pubkey(seed: &str) -> (String, String) {
    let hash = Sha256::digest(seed.as_bytes());
    let signing_key = SigningKey::from_bytes(&hash).unwrap();
    let verify_key = signing_key.verifying_key();
    let priv_bytes: FieldBytes = signing_key.to_bytes();
    let priv_hex = hex::encode(priv_bytes.as_slice());
    (
        priv_hex,
        hex::encode(verify_key.to_encoded_point(true).as_bytes()),
    )
}

//! Certificate and revocation wire types shared with VhennCoin nodes.
//!
//! The canonical signed byte strings must stay byte-for-byte identical to
//! `vhenncoin_enet/src/foundation/certificate.rs`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::shared::error::AppError;

pub const CERTIFICATE_TAG: &str = "VHENNCOIN:NODE_CERTIFICATE:v1";
pub const REVOCATION_TAG: &str = "VHENNCOIN:NODE_REVOCATION:v1";

/// A Foundation-signed certificate authorising a node to join the network.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeCertificate {
    pub network_identifier: String,
    pub node_public_key: String,
    pub ip_address: String,
    pub issued_at: i64,
    pub serial_number: String,
    pub signature: String,
}

impl NodeCertificate {
    pub fn payload(&self) -> Vec<u8> {
        format!(
            "{CERTIFICATE_TAG}\nnetwork_identifier={}\nnode_public_key={}\nip_address={}\nissued_at={}\nserial_number={}",
            self.network_identifier,
            self.node_public_key.to_ascii_lowercase(),
            self.ip_address,
            self.issued_at,
            self.serial_number,
        )
        .into_bytes()
    }

    pub fn network_identifier_for(node_public_key_hex: &str) -> Result<String, AppError> {
        let bytes = hex::decode(node_public_key_hex.trim()).map_err(|err| {
            AppError::BadRequestError(format!("invalid node public key hex: {err}"))
        })?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        Ok(hex::encode(hasher.finalize()))
    }
}

/// A Foundation-signed revocation of a node's certificate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevocationNotice {
    pub network_identifier: String,
    pub node_public_key: String,
    pub ip_address: String,
    pub issued_at: i64,
    pub serial_number: String,
    pub reason: String,
    pub signer_public_key: String,
    pub signature: String,
}

impl RevocationNotice {
    pub fn payload(&self) -> Vec<u8> {
        format!(
            "{REVOCATION_TAG}\nnetwork_identifier={}\nnode_public_key={}\nip_address={}\nissued_at={}\nserial_number={}\nreason={}\nsigner_public_key={}",
            self.network_identifier,
            self.node_public_key.to_ascii_lowercase(),
            self.ip_address,
            self.issued_at,
            self.serial_number,
            self.reason,
            self.signer_public_key.to_ascii_lowercase(),
        )
        .into_bytes()
    }
}

/// Messages pushed from the Foundation server to a node's admin TCP endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AdminRequest {
    Certificate(NodeCertificate),
    Revocation(RevocationNotice),
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AdminResponse {
    Accepted { message: String },
    Rejected { message: String },
}

impl AdminResponse {
    pub fn is_accepted(&self) -> bool {
        matches!(self, AdminResponse::Accepted { .. })
    }

    pub fn message(&self) -> &str {
        match self {
            AdminResponse::Accepted { message } | AdminResponse::Rejected { message } => message,
        }
    }
}

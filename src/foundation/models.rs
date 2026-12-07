use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::foundation::certificate::NodeCertificate;

/// A node approved by the Foundation.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct VhenncoinNode {
    pub id: String,
    pub node_id: String,
    pub ip_address: String,
    pub admin_port: i32,
    pub public_key: String,
    pub network_identifier: String,
    pub certificate_signature: String,
    pub cert_serial_number: String,
    pub issued_at: DateTime<Utc>,
    pub status: String,
    pub stake_address: String,
    pub stake_amount: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A revoked node (Foundation audit trail and blacklist source).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct BannedNode {
    pub id: String,
    pub node_id: String,
    pub ip_address: String,
    pub public_key: String,
    pub network_identifier: String,
    pub cert_serial_number: String,
    pub reason: String,
    pub signer_public_key: String,
    pub revocation_signature: String,
    pub revoked_at: DateTime<Utc>,
}

/// Body for `POST /admin/foundation/nodes`.
///
/// `signature` is the raw certificate signature produced by the Foundation. It
/// may also be supplied as `certificate_signature` for readability.
#[derive(Debug, Clone, Deserialize)]
pub struct AddNodeReq {
    #[serde(default)]
    pub node_id: Option<String>,
    pub ip_address: String,
    #[serde(default)]
    pub admin_port: Option<i32>,
    pub public_key: String,
    #[serde(alias = "certificate_signature")]
    pub signature: String,
    #[serde(default)]
    pub serial_number: Option<String>,
    /// Unix seconds. Defaults to now.
    #[serde(default)]
    pub issued_at: Option<i64>,
    #[serde(default)]
    pub network_identifier: Option<String>,
    /// Optional stake address for a manually inserted certificate. The normal
    /// join flow always records this; the offline admin path may omit it.
    #[serde(default)]
    pub stake_address: Option<String>,
}

/// Result of adding a node: the stored row plus whether the certificate was
/// successfully pushed to the node over TCP.
#[derive(Debug, Clone, Serialize)]
pub struct AddNodeResp {
    pub node: VhenncoinNode,
    pub delivered: bool,
    pub delivery_message: String,
}

/// A node's signed request to join the network.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct NodeJoinRequest {
    pub id: String,
    pub node_public_key: String,
    pub network_identifier: String,
    pub ip_address: String,
    pub admin_port: i32,
    pub requested_at: DateTime<Utc>,
    pub request_signature: String,
    pub status: String,
    /// Stake wallet configured on the node that paid the validator stake.
    pub stake_address: String,
    /// Confirmed stake amount reported by the chain at request time.
    pub stake_amount: String,
    pub cert_serial_number: Option<String>,
    pub certificate_signature: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    pub decision_reason: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Body for the public `POST /api/v1/foundation/join` endpoint.
///
/// `signature` covers the canonical join payload defined in the node crate.
#[derive(Debug, Clone, Deserialize)]
pub struct JoinRequestReq {
    pub node_public_key: String,
    pub network_identifier: String,
    /// Chain the stake was paid on. Must match `VHENNCOIN_CHAIN_ID`.
    pub chain_id: u64,
    /// Stake wallet configured on the node that paid the validator stake.
    pub stake_address: String,
    #[serde(default)]
    pub ip_address: String,
    pub admin_port: u16,
    pub requested_at: i64,
    pub signature: String,
}

/// Public response to a join request / status poll.
#[derive(Debug, Clone, Serialize)]
pub struct JoinRequestResp {
    pub status: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate: Option<NodeCertificate>,
}

/// Optional overrides when an admin approves a request.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApproveJoinReq {
    #[serde(default)]
    pub ip_address: Option<String>,
    #[serde(default)]
    pub admin_port: Option<i32>,
    #[serde(default)]
    pub serial_number: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RejectJoinReq {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApproveJoinResp {
    pub request: NodeJoinRequest,
    pub node: VhenncoinNode,
    pub certificate: NodeCertificate,
    pub delivered: bool,
    pub delivery_message: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RevokeNodeReq {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RevokeNodeResp {
    pub node: VhenncoinNode,
    pub banned: BannedNode,
    pub delivered: usize,
    pub failed: usize,
    pub delivery_messages: Vec<String>,
}

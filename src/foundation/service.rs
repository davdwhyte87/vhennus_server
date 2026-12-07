use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use k256::ecdsa::signature::Verifier;
use k256::ecdsa::{Signature, VerifyingKey};
use serde::Serialize;
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

use crate::foundation::certificate::{
    AdminRequest, AdminResponse, NodeCertificate, RevocationNotice,
};
use crate::foundation::keys;
use crate::foundation::models::{
    AddNodeReq, AddNodeResp, ApproveJoinReq, ApproveJoinResp, BannedNode, JoinRequestReq,
    JoinRequestResp, NodeJoinRequest, RevokeNodeResp, VhenncoinNode,
};
use crate::foundation::repository::FoundationRepo;
use crate::foundation::stake;
use crate::shared::config::CONFIG;
use crate::shared::error::AppError;

const NODE_ADMIN_TIMEOUT: Duration = Duration::from_secs(10);
const JOIN_REQUEST_TAG: &str = "VHENNCOIN:NODE_JOIN_REQUEST:v2";

pub struct FoundationService;

impl FoundationService {
    pub async fn list_nodes(pool: &PgPool) -> Result<Vec<VhenncoinNode>, AppError> {
        FoundationRepo::list_nodes(pool).await
    }

    pub async fn list_banned(pool: &PgPool) -> Result<Vec<BannedNode>, AppError> {
        FoundationRepo::list_banned(pool).await
    }

    pub async fn stats(pool: &PgPool) -> Result<(i64, i64), AppError> {
        FoundationRepo::node_count(pool).await
    }

    /// Register an approved node and push its certificate to the node.
    pub async fn add_node(pool: &PgPool, req: AddNodeReq) -> Result<AddNodeResp, AppError> {
        let public_key = req.public_key.trim().to_ascii_lowercase();
        if public_key.is_empty() {
            return Err(AppError::BadRequestError(
                "public_key is required".to_string(),
            ));
        }
        // Validate that the key is a real SEC1 point before storing it.
        let key_bytes = hex::decode(&public_key)
            .map_err(|err| AppError::BadRequestError(format!("invalid public_key hex: {err}")))?;
        k256::ecdsa::VerifyingKey::from_sec1_bytes(&key_bytes)
            .map_err(|err| AppError::BadRequestError(format!("invalid public_key: {err}")))?;

        // The offline admin path may record any stake wallet, or none at all.
        // It bypasses the normal stake-gated join flow by design.
        let stake_address = req
            .stake_address
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase();

        let computed_network_id = NodeCertificate::network_identifier_for(&public_key)?;
        if let Some(given) = req.network_identifier.as_deref() {
            if !given.eq_ignore_ascii_case(&computed_network_id) {
                return Err(AppError::BadRequestError(
                    "network_identifier does not match the public key".to_string(),
                ));
            }
        }

        let issued_at_ts = req.issued_at.unwrap_or_else(|| Utc::now().timestamp());
        let issued_at = Utc
            .timestamp_opt(issued_at_ts, 0)
            .single()
            .ok_or_else(|| AppError::BadRequestError("issued_at is out of range".to_string()))?;
        let serial_number = req
            .serial_number
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("{:016x}", rand::random::<u64>()));
        let admin_port = req.admin_port.unwrap_or(7001);
        let ip_address = req.ip_address.trim().to_string();
        if ip_address.is_empty() {
            return Err(AppError::BadRequestError(
                "ip_address is required".to_string(),
            ));
        }
        let node_id = req
            .node_id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let certificate = NodeCertificate {
            network_identifier: computed_network_id,
            node_public_key: public_key.clone(),
            ip_address: ip_address.clone(),
            issued_at: issued_at_ts,
            serial_number: serial_number.clone(),
            signature: req.signature.trim().to_string(),
        };

        // The Foundation must actually have signed this certificate. This is
        // what stops an arbitrary admin-pasted string from approving a node.
        keys::verify_foundation_signature(&certificate.payload(), &certificate.signature)?;

        if FoundationRepo::find_by_public_key(pool, &public_key)
            .await?
            .is_some()
        {
            return Err(AppError::AlreadyExistsError);
        }

        let now = Utc::now();
        let node = VhenncoinNode {
            id: Uuid::new_v4().to_string(),
            node_id,
            ip_address,
            admin_port,
            public_key,
            network_identifier: certificate.network_identifier.clone(),
            certificate_signature: certificate.signature.clone(),
            cert_serial_number: serial_number,
            issued_at,
            status: "approved".to_string(),
            stake_address,
            stake_amount: "0".to_string(),
            created_at: now,
            updated_at: now,
        };

        FoundationRepo::insert_node(pool, &node).await?;

        let addr = format!("{}:{}", node.ip_address, node.admin_port);
        let delivery = send_admin_request(&addr, &AdminRequest::Certificate(certificate)).await;

        match &delivery {
            Ok(response) if response.is_accepted() => {
                log::info!("certificate delivered to node {} at {addr}", node.node_id);
            }
            Ok(response) => {
                log::warn!(
                    "node {} rejected its certificate at {addr}: {}",
                    node.node_id,
                    response.message()
                );
            }
            Err(err) => {
                log::warn!(
                    "could not deliver certificate to node {} at {addr}: {err}",
                    node.node_id
                );
            }
        }

        Ok(AddNodeResp {
            node,
            delivered: delivery
                .as_ref()
                .map(|response| response.is_accepted())
                .unwrap_or(false),
            delivery_message: match delivery {
                Ok(response) => response.message().to_string(),
                Err(err) => err,
            },
        })
    }

    /// Revoke a node, store the revocation and broadcast it to every other
    /// approved node.
    ///
    /// Nodes turn the signed notice into an on-chain `ValidatorRemoval`
    /// transaction, so revocation also updates the consensus validator set.
    pub async fn revoke_node(
        pool: &PgPool,
        id: &str,
        reason: Option<String>,
    ) -> Result<RevokeNodeResp, AppError> {
        let node = FoundationRepo::get_node(pool, id).await?;
        if node.status == "revoked" {
            return Err(AppError::BadRequestError(
                "node is already revoked".to_string(),
            ));
        }

        let reason = reason
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "revoked by foundation".to_string());
        let issued_at = Utc::now().timestamp();

        let mut notice = RevocationNotice {
            network_identifier: node.network_identifier.clone(),
            node_public_key: node.public_key.clone(),
            ip_address: node.ip_address.clone(),
            issued_at,
            serial_number: node.cert_serial_number.clone(),
            reason: reason.clone(),
            signer_public_key: keys::primary_public_key()?,
            signature: String::new(),
        };
        let (signer_public_key, signature) = keys::sign_with_foundation(&notice.payload())?;
        notice.signer_public_key = signer_public_key.clone();
        notice.signature = signature.clone();

        let revoked_at = Utc::now();
        let banned = BannedNode {
            id: Uuid::new_v4().to_string(),
            node_id: node.node_id.clone(),
            ip_address: node.ip_address.clone(),
            public_key: node.public_key.clone(),
            network_identifier: node.network_identifier.clone(),
            cert_serial_number: node.cert_serial_number.clone(),
            reason,
            signer_public_key,
            revocation_signature: signature,
            revoked_at,
        };
        FoundationRepo::insert_banned(pool, &banned).await?;
        let node = FoundationRepo::set_node_status(pool, id, "revoked").await?;

        // Deliver to the revoked node first so it stops operating and adds
        // itself to its local blacklist, then to every other approved node.
        // Offline nodes catch up later by downloading blacklists from peers
        // when they reconnect.
        let mut targets = vec![node.clone()];
        targets.extend(
            FoundationRepo::list_active_nodes(pool)
                .await?
                .into_iter()
                .filter(|other| other.id != node.id),
        );
        let mut delivered = 0usize;
        let mut failed = 0usize;
        let mut delivery_messages = Vec::new();

        for target in targets {
            let addr = format!("{}:{}", target.ip_address, target.admin_port);
            match send_admin_request(&addr, &AdminRequest::Revocation(notice.clone())).await {
                Ok(response) if response.is_accepted() => {
                    delivered += 1;
                    delivery_messages.push(format!("{addr}: {}", response.message()));
                }
                Ok(response) => {
                    failed += 1;
                    delivery_messages.push(format!("{addr}: rejected ({})", response.message()));
                }
                Err(err) => {
                    failed += 1;
                    delivery_messages.push(format!("{addr}: {err}"));
                }
            }
        }

        log::info!(
            "revoked vhenncoin node {} (delivered to {delivered}, failed {failed})",
            node.node_id
        );

        Ok(RevokeNodeResp {
            node,
            banned,
            delivered,
            failed,
            delivery_messages,
        })
    }

    /// Fetch a certificate that the Foundation already signed, for inspection.
    pub async fn get_node(pool: &PgPool, id: &str) -> Result<VhenncoinNode, AppError> {
        FoundationRepo::get_node(pool, id).await
    }

    /// Record (or refresh) a node's signed join request.
    ///
    /// The node signature is verified here, so a request cannot claim someone
    /// else's public key. `source_ip` is used only when the node did not send
    /// an explicit advertised address.
    pub async fn submit_join_request(
        pool: &PgPool,
        req: JoinRequestReq,
        source_ip: Option<String>,
    ) -> Result<JoinRequestResp, AppError> {
        let public_key = req.node_public_key.trim().to_ascii_lowercase();
        let key = parse_node_key(&public_key)?;

        if req.chain_id != CONFIG.vhenncoin_chain_id {
            return Err(AppError::BadRequestError(format!(
                "chain_id {} does not match this Foundation network ({})",
                req.chain_id, CONFIG.vhenncoin_chain_id
            )));
        }

        let stake_address = req.stake_address.trim().to_ascii_lowercase();
        if stake_address.is_empty() {
            return Err(AppError::BadRequestError(
                "stake_address is required; configure [node].stake_address on the node".to_string(),
            ));
        }

        let computed_network_id = NodeCertificate::network_identifier_for(&public_key)?;
        if !req
            .network_identifier
            .trim()
            .eq_ignore_ascii_case(&computed_network_id)
        {
            return Err(AppError::BadRequestError(
                "network_identifier does not match the node public key".to_string(),
            ));
        }

        if req.admin_port == 0 {
            return Err(AppError::BadRequestError(
                "admin_port must be between 1 and 65535".to_string(),
            ));
        }

        // Verify exactly what the node signed. Only afterwards may we replace an
        // empty advertised address with the HTTP source address.
        let signed_ip = req.ip_address.trim().to_string();
        let payload = join_request_payload(
            req.chain_id,
            &public_key,
            &stake_address,
            &signed_ip,
            req.admin_port,
            req.requested_at,
        );
        verify_node_signature(&key, &payload, &req.signature)?;

        let ip_address = if signed_ip.is_empty() {
            source_ip
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    AppError::BadRequestError(
                        "ip_address is required (or send the request from the node)".to_string(),
                    )
                })?
        } else {
            signed_ip
        };

        let requested_at = Utc
            .timestamp_opt(req.requested_at, 0)
            .single()
            .ok_or_else(|| AppError::BadRequestError("requested_at is out of range".to_string()))?;

        if FoundationRepo::find_banned_by_public_key(pool, &public_key)
            .await?
            .is_some()
        {
            return Ok(JoinRequestResp {
                status: "rejected".to_string(),
                message: "this node has been revoked by the foundation".to_string(),
                certificate: None,
            });
        }

        if let Some(node) = FoundationRepo::find_by_public_key(pool, &public_key).await? {
            return Ok(JoinRequestResp {
                status: node.status.clone(),
                message: "node is already registered".to_string(),
                certificate: Some(certificate_from_node(&node)),
            });
        }

        // Stake must already be finalised before the Foundation records an
        // approval request. The node polls the same chain status before it
        // calls this endpoint, so this is normally a cheap re-check.
        let status = stake::fetch(&stake_address, CONFIG.vhenncoin_chain_id).await?;
        if !status.synced
            || !status.confirmed
            || status.confirmed_value() < stake::MIN_STAKE_BASE_UNITS
        {
            return Ok(JoinRequestResp {
                status: "awaiting_stake".to_string(),
                message: format!(
                    "stake is not confirmed on chain yet: {} of {} base units confirmed",
                    status.confirmed_amount,
                    stake::MIN_STAKE_BASE_UNITS
                ),
                certificate: None,
            });
        }
        if status.registered {
            return Ok(JoinRequestResp {
                status: "rejected".to_string(),
                message: "stake address is already bound to another validator".to_string(),
                certificate: None,
            });
        }
        let stake_amount = status.confirmed_amount.clone();

        let now = Utc::now();
        let mut request = NodeJoinRequest {
            id: Uuid::new_v4().to_string(),
            node_public_key: public_key.clone(),
            network_identifier: computed_network_id,
            ip_address,
            admin_port: req.admin_port as i32,
            requested_at,
            request_signature: req.signature,
            status: "pending".to_string(),
            stake_address,
            stake_amount,
            cert_serial_number: None,
            certificate_signature: None,
            issued_at: None,
            decision_reason: None,
            decided_at: None,
            created_at: now,
            updated_at: now,
        };

        let stored = match FoundationRepo::find_join_by_public_key(pool, &public_key).await? {
            Some(existing) => {
                if existing.status == "approved" {
                    FoundationRepo::get_join_request(pool, &existing.id).await?
                } else if existing.status == "rejected" {
                    existing
                } else {
                    // Keep the row id stable so the update targets the existing
                    // request instead of a freshly generated one.
                    request.id = existing.id;
                    FoundationRepo::update_pending_join_request(pool, &request).await?
                }
            }
            None => {
                FoundationRepo::insert_join_request(pool, &request).await?;
                request
            }
        };

        Ok(JoinRequestResp {
            status: stored.status.clone(),
            message: match stored.status.as_str() {
                "approved" => "node is approved; certificate issued".to_string(),
                "rejected" => stored
                    .decision_reason
                    .clone()
                    .unwrap_or_else(|| "node request was rejected".to_string()),
                _ => "join request received; waiting for foundation approval".to_string(),
            },
            certificate: None,
        })
    }

    /// Current approval state for a node, used by GET (poll) requests.
    pub async fn join_status(pool: &PgPool, public_key: &str) -> Result<JoinRequestResp, AppError> {
        let public_key = public_key.trim().to_ascii_lowercase();
        if FoundationRepo::find_banned_by_public_key(pool, &public_key)
            .await?
            .is_some()
        {
            return Ok(JoinRequestResp {
                status: "rejected".to_string(),
                message: "this node has been revoked by the foundation".to_string(),
                certificate: None,
            });
        }
        if let Some(node) = FoundationRepo::find_by_public_key(pool, &public_key).await? {
            return Ok(JoinRequestResp {
                status: node.status.clone(),
                message: "node is already registered".to_string(),
                certificate: Some(certificate_from_node(&node)),
            });
        }
        match FoundationRepo::find_join_by_public_key(pool, &public_key).await? {
            Some(request) => Ok(JoinRequestResp {
                status: request.status.clone(),
                message: request
                    .decision_reason
                    .clone()
                    .unwrap_or_else(|| "waiting for foundation approval".to_string()),
                certificate: None,
            }),
            None => Ok(JoinRequestResp {
                status: "unknown".to_string(),
                message: "no join request has been received for this node".to_string(),
                certificate: None,
            }),
        }
    }

    pub async fn list_join_requests(pool: &PgPool) -> Result<Vec<NodeJoinRequest>, AppError> {
        FoundationRepo::list_join_requests(pool).await
    }

    /// Approve a pending request: sign its certificate, store the node, and
    /// push the certificate to the node's admin endpoint.
    pub async fn approve_join_request(
        pool: &PgPool,
        id: &str,
        options: ApproveJoinReq,
    ) -> Result<ApproveJoinResp, AppError> {
        let request = FoundationRepo::get_join_request(pool, id).await?;
        if request.status == "approved" {
            return Err(AppError::BadRequestError(
                "request has already been approved".to_string(),
            ));
        }
        if request.status == "rejected" {
            return Err(AppError::BadRequestError(
                "request was rejected; ask the node to submit a new request".to_string(),
            ));
        }
        if FoundationRepo::find_by_public_key(pool, &request.node_public_key)
            .await?
            .is_some()
        {
            return Err(AppError::AlreadyExistsError);
        }

        // Re-check stake at approval time. A request may have waited in the
        // admin queue, and the stake address could have been bound to another
        // node in the meantime.
        if request.stake_address.trim().is_empty() {
            return Err(AppError::BadRequestError(
                "join request has no stake address; ask the node to configure \
                 [node].stake_address and submit a new request"
                    .to_string(),
            ));
        }
        let status = stake::fetch(&request.stake_address, CONFIG.vhenncoin_chain_id).await?;
        if !status.synced
            || !status.confirmed
            || status.confirmed_value() < stake::MIN_STAKE_BASE_UNITS
        {
            return Err(AppError::BadRequestError(
                "node stake is not confirmed on chain; refusing to approve".to_string(),
            ));
        }
        if status.registered {
            return Err(AppError::BadRequestError(
                "stake address is already bound to another validator".to_string(),
            ));
        }
        let stake_amount = status.confirmed_amount.clone();

        let ip_address = options
            .ip_address
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| request.ip_address.clone());
        let admin_port = options.admin_port.unwrap_or(request.admin_port);
        if !(1..=65535).contains(&admin_port) {
            return Err(AppError::BadRequestError(
                "admin_port must be between 1 and 65535".to_string(),
            ));
        }
        let serial_number = options
            .serial_number
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("{:016x}", rand::random::<u64>()));
        let issued_at_ts = Utc::now().timestamp();
        let issued_at = Utc
            .timestamp_opt(issued_at_ts, 0)
            .single()
            .ok_or_else(|| AppError::BadRequestError("issued_at is out of range".to_string()))?;

        let mut certificate = NodeCertificate {
            network_identifier: request.network_identifier.clone(),
            node_public_key: request.node_public_key.clone(),
            ip_address: ip_address.clone(),
            issued_at: issued_at_ts,
            serial_number: serial_number.clone(),
            signature: String::new(),
        };
        let (_, signature) = keys::sign_with_foundation(&certificate.payload())?;
        certificate.signature = signature.clone();

        let now = Utc::now();
        let node = VhenncoinNode {
            id: Uuid::new_v4().to_string(),
            node_id: request.id.clone(),
            ip_address,
            admin_port,
            public_key: request.node_public_key.clone(),
            network_identifier: request.network_identifier.clone(),
            certificate_signature: signature,
            cert_serial_number: serial_number,
            issued_at,
            status: "approved".to_string(),
            stake_address: request.stake_address.clone(),
            stake_amount,
            created_at: now,
            updated_at: now,
        };
        FoundationRepo::insert_node(pool, &node).await?;
        let request = FoundationRepo::approve_join_request(
            pool,
            &request.id,
            &node.cert_serial_number,
            &node.certificate_signature,
            issued_at,
        )
        .await?;

        let addr = format!("{}:{}", node.ip_address, node.admin_port);
        let delivery =
            send_admin_request(&addr, &AdminRequest::Certificate(certificate.clone())).await;
        let (delivered, delivery_message) = match delivery {
            Ok(response) => (response.is_accepted(), response.message().to_string()),
            Err(err) => (false, err),
        };

        Ok(ApproveJoinResp {
            request,
            node,
            certificate,
            delivered,
            delivery_message,
        })
    }

    pub async fn reject_join_request(
        pool: &PgPool,
        id: &str,
        reason: Option<String>,
    ) -> Result<NodeJoinRequest, AppError> {
        let reason = reason
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "rejected by foundation".to_string());
        FoundationRepo::reject_join_request(pool, id, &reason).await
    }
}

fn parse_node_key(public_key: &str) -> Result<VerifyingKey, AppError> {
    let bytes = hex::decode(public_key.trim())
        .map_err(|err| AppError::BadRequestError(format!("invalid node public key hex: {err}")))?;
    VerifyingKey::from_sec1_bytes(&bytes)
        .map_err(|err| AppError::BadRequestError(format!("invalid node public key: {err}")))
}

fn join_request_payload(
    chain_id: u64,
    node_public_key: &str,
    stake_address: &str,
    ip_address: &str,
    admin_port: u16,
    requested_at: i64,
) -> Vec<u8> {
    format!(
        "{JOIN_REQUEST_TAG}\nchain_id={chain_id}\nnode_public_key={}\nstake_address={}\nip_address={}\nadmin_port={}\nrequested_at={}",
        node_public_key.to_ascii_lowercase(),
        stake_address.to_ascii_lowercase(),
        ip_address,
        admin_port,
        requested_at,
    )
    .into_bytes()
}

fn verify_node_signature(
    key: &VerifyingKey,
    payload: &[u8],
    signature_hex: &str,
) -> Result<(), AppError> {
    let bytes = hex::decode(signature_hex.trim()).map_err(|err| {
        AppError::BadRequestError(format!("invalid join request signature hex: {err}"))
    })?;
    let signature = Signature::from_slice(&bytes).map_err(|err| {
        AppError::BadRequestError(format!("invalid join request signature: {err}"))
    })?;
    key.verify(payload, &signature).map_err(|_| {
        AppError::BadRequestError(
            "join request signature was not produced by the node public key".to_string(),
        )
    })
}

/// Rebuild the certificate the Foundation previously signed for a stored node.
pub fn certificate_from_node(node: &VhenncoinNode) -> NodeCertificate {
    NodeCertificate {
        network_identifier: node.network_identifier.clone(),
        node_public_key: node.public_key.clone(),
        ip_address: node.ip_address.clone(),
        issued_at: node.issued_at.timestamp(),
        serial_number: node.cert_serial_number.clone(),
        signature: node.certificate_signature.clone(),
    }
}

/// Send one length-prefixed JSON admin request to a node and read its reply.
pub async fn send_admin_request(
    addr: &str,
    request: &AdminRequest,
) -> Result<AdminResponse, String> {
    let mut stream = tokio::time::timeout(NODE_ADMIN_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| format!("timed out connecting to {addr}"))?
        .map_err(|err| format!("connect to {addr} failed: {err}"))?;

    let body = serde_json::to_vec(request).map_err(|err| err.to_string())?;
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .await
        .map_err(|err| format!("write to {addr} failed: {err}"))?;
    stream
        .write_all(&body)
        .await
        .map_err(|err| format!("write to {addr} failed: {err}"))?;
    stream
        .flush()
        .await
        .map_err(|err| format!("write to {addr} failed: {err}"))?;

    let mut len_bytes = [0u8; 4];
    tokio::time::timeout(NODE_ADMIN_TIMEOUT, stream.read_exact(&mut len_bytes))
        .await
        .map_err(|_| format!("timed out reading reply from {addr}"))?
        .map_err(|err| format!("read from {addr} failed: {err}"))?;
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len == 0 || len > 1024 * 1024 {
        return Err(format!("invalid reply length {len} from {addr}"));
    }
    let mut body = vec![0u8; len];
    tokio::time::timeout(NODE_ADMIN_TIMEOUT, stream.read_exact(&mut body))
        .await
        .map_err(|_| format!("timed out reading reply body from {addr}"))?
        .map_err(|err| format!("read from {addr} failed: {err}"))?;
    serde_json::from_slice(&body).map_err(|err| format!("invalid reply from {addr}: {err}"))
}

/// Serialize any value as JSON, used by the controller for `GenericResp`.
pub fn to_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[allow(dead_code)]
fn _touch_datetime(value: DateTime<Utc>) -> DateTime<Utc> {
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_payload_matches_node_protocol_v2() {
        let payload = join_request_payload(4242, "02AA", "AABB", "127.0.0.1", 7001, 123);
        assert_eq!(
            String::from_utf8(payload).unwrap(),
            "VHENNCOIN:NODE_JOIN_REQUEST:v2\nchain_id=4242\nnode_public_key=02aa\n\
             stake_address=aabb\nip_address=127.0.0.1\nadmin_port=7001\nrequested_at=123"
        );
    }
}

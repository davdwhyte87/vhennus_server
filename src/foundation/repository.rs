use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::foundation::models::{BannedNode, NodeJoinRequest, VhenncoinNode};
use crate::shared::error::AppError;

pub struct FoundationRepo;

const NODE_COLUMNS: &str = "id, node_id, ip_address, admin_port, public_key, network_identifier, \
    certificate_signature, cert_serial_number, issued_at, status, stake_address, stake_amount, \
    created_at, updated_at";

const JOIN_COLUMNS: &str = "id, node_public_key, network_identifier, ip_address, admin_port, \
    requested_at, request_signature, status, stake_address, stake_amount, cert_serial_number, \
    certificate_signature, issued_at, decision_reason, decided_at, created_at, updated_at";

impl FoundationRepo {
    pub async fn list_nodes(pool: &PgPool) -> Result<Vec<VhenncoinNode>, AppError> {
        let query = format!("SELECT {NODE_COLUMNS} FROM vhenncoin_nodes ORDER BY created_at DESC");
        sqlx::query_as::<_, VhenncoinNode>(&query)
            .fetch_all(pool)
            .await
            .map_err(|err| {
                log::error!("error listing vhenncoin nodes: {err}");
                AppError::FetchDataError
            })
    }

    pub async fn get_node(pool: &PgPool, id: &str) -> Result<VhenncoinNode, AppError> {
        let query = format!("SELECT {NODE_COLUMNS} FROM vhenncoin_nodes WHERE id = $1");
        sqlx::query_as::<_, VhenncoinNode>(&query)
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|err| {
                log::error!("error fetching vhenncoin node: {err}");
                AppError::FetchDataError
            })?
            .ok_or_else(|| AppError::NotFoundError("vhenncoin_node".to_string(), id.to_string()))
    }

    pub async fn find_by_public_key(
        pool: &PgPool,
        public_key: &str,
    ) -> Result<Option<VhenncoinNode>, AppError> {
        let query = format!(
            "SELECT {NODE_COLUMNS} FROM vhenncoin_nodes WHERE LOWER(public_key) = LOWER($1)"
        );
        sqlx::query_as::<_, VhenncoinNode>(&query)
            .bind(public_key)
            .fetch_optional(pool)
            .await
            .map_err(|err| {
                log::error!("error finding vhenncoin node by key: {err}");
                AppError::FetchDataError
            })
    }

    pub async fn insert_node(pool: &PgPool, node: &VhenncoinNode) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO vhenncoin_nodes (
                id, node_id, ip_address, admin_port, public_key, network_identifier,
                certificate_signature, cert_serial_number, issued_at, status, stake_address,
                stake_amount, created_at, updated_at
             ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)",
        )
        .bind(&node.id)
        .bind(&node.node_id)
        .bind(&node.ip_address)
        .bind(node.admin_port)
        .bind(&node.public_key)
        .bind(&node.network_identifier)
        .bind(&node.certificate_signature)
        .bind(&node.cert_serial_number)
        .bind(node.issued_at)
        .bind(&node.status)
        .bind(&node.stake_address)
        .bind(&node.stake_amount)
        .bind(node.created_at)
        .bind(node.updated_at)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error inserting vhenncoin node: {err}");
            if err.to_string().contains("duplicate key") {
                AppError::AlreadyExistsError
            } else {
                AppError::DBInsertError
            }
        })?;
        Ok(())
    }

    pub async fn set_node_status(
        pool: &PgPool,
        id: &str,
        status: &str,
    ) -> Result<VhenncoinNode, AppError> {
        sqlx::query("UPDATE vhenncoin_nodes SET status = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(status)
            .execute(pool)
            .await
            .map_err(|err| {
                log::error!("error updating vhenncoin node status: {err}");
                AppError::DBUpdateError
            })?;
        Self::get_node(pool, id).await
    }

    pub async fn list_active_nodes(pool: &PgPool) -> Result<Vec<VhenncoinNode>, AppError> {
        let query = format!(
            "SELECT {NODE_COLUMNS} FROM vhenncoin_nodes WHERE status = 'approved' ORDER BY created_at"
        );
        sqlx::query_as::<_, VhenncoinNode>(&query)
            .fetch_all(pool)
            .await
            .map_err(|err| {
                log::error!("error listing active vhenncoin nodes: {err}");
                AppError::FetchDataError
            })
    }

    pub async fn insert_banned(pool: &PgPool, banned: &BannedNode) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO vhenncoin_banned_nodes (
                id, node_id, ip_address, public_key, network_identifier, cert_serial_number,
                reason, signer_public_key, revocation_signature, revoked_at
             ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(&banned.id)
        .bind(&banned.node_id)
        .bind(&banned.ip_address)
        .bind(&banned.public_key)
        .bind(&banned.network_identifier)
        .bind(&banned.cert_serial_number)
        .bind(&banned.reason)
        .bind(&banned.signer_public_key)
        .bind(&banned.revocation_signature)
        .bind(banned.revoked_at)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error inserting banned vhenncoin node: {err}");
            AppError::DBInsertError
        })?;
        Ok(())
    }

    pub async fn list_banned(pool: &PgPool) -> Result<Vec<BannedNode>, AppError> {
        sqlx::query_as::<_, BannedNode>(
            "SELECT id, node_id, ip_address, public_key, network_identifier, cert_serial_number,
                    reason, signer_public_key, revocation_signature, revoked_at
             FROM vhenncoin_banned_nodes ORDER BY revoked_at DESC",
        )
        .fetch_all(pool)
        .await
        .map_err(|err| {
            log::error!("error listing banned vhenncoin nodes: {err}");
            AppError::FetchDataError
        })
    }

    pub async fn find_banned_by_public_key(
        pool: &PgPool,
        public_key: &str,
    ) -> Result<Option<BannedNode>, AppError> {
        sqlx::query_as::<_, BannedNode>(
            "SELECT id, node_id, ip_address, public_key, network_identifier, cert_serial_number,
                    reason, signer_public_key, revocation_signature, revoked_at
             FROM vhenncoin_banned_nodes
             WHERE LOWER(public_key) = LOWER($1)
             ORDER BY revoked_at DESC LIMIT 1",
        )
        .bind(public_key)
        .fetch_optional(pool)
        .await
        .map_err(|err| {
            log::error!("error finding banned node by key: {err}");
            AppError::FetchDataError
        })
    }

    pub async fn node_count(pool: &PgPool) -> Result<(i64, i64), AppError> {
        let approved: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vhenncoin_nodes WHERE status = 'approved'")
                .fetch_one(pool)
                .await
                .map_err(|_| AppError::FetchDataError)?;
        let banned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vhenncoin_banned_nodes")
            .fetch_one(pool)
            .await
            .map_err(|_| AppError::FetchDataError)?;
        Ok((approved, banned))
    }

    pub async fn list_join_requests(pool: &PgPool) -> Result<Vec<NodeJoinRequest>, AppError> {
        let query =
            format!("SELECT {JOIN_COLUMNS} FROM vhenncoin_join_requests ORDER BY created_at DESC");
        sqlx::query_as::<_, NodeJoinRequest>(&query)
            .fetch_all(pool)
            .await
            .map_err(|err| {
                log::error!("error listing join requests: {err}");
                AppError::FetchDataError
            })
    }

    pub async fn get_join_request(pool: &PgPool, id: &str) -> Result<NodeJoinRequest, AppError> {
        let query = format!("SELECT {JOIN_COLUMNS} FROM vhenncoin_join_requests WHERE id = $1");
        sqlx::query_as::<_, NodeJoinRequest>(&query)
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|err| {
                log::error!("error fetching join request: {err}");
                AppError::FetchDataError
            })?
            .ok_or_else(|| {
                AppError::NotFoundError("vhenncoin_join_request".to_string(), id.to_string())
            })
    }

    pub async fn find_join_by_public_key(
        pool: &PgPool,
        public_key: &str,
    ) -> Result<Option<NodeJoinRequest>, AppError> {
        let query = format!(
            "SELECT {JOIN_COLUMNS} FROM vhenncoin_join_requests \
             WHERE LOWER(node_public_key) = LOWER($1)"
        );
        sqlx::query_as::<_, NodeJoinRequest>(&query)
            .bind(public_key)
            .fetch_optional(pool)
            .await
            .map_err(|err| {
                log::error!("error finding join request by key: {err}");
                AppError::FetchDataError
            })
    }

    pub async fn insert_join_request(
        pool: &PgPool,
        request: &NodeJoinRequest,
    ) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO vhenncoin_join_requests (
                id, node_public_key, network_identifier, ip_address, admin_port, requested_at,
                request_signature, status, stake_address, stake_amount, created_at, updated_at
             ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
        )
        .bind(&request.id)
        .bind(&request.node_public_key)
        .bind(&request.network_identifier)
        .bind(&request.ip_address)
        .bind(request.admin_port)
        .bind(request.requested_at)
        .bind(&request.request_signature)
        .bind(&request.status)
        .bind(&request.stake_address)
        .bind(&request.stake_amount)
        .bind(request.created_at)
        .bind(request.updated_at)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error inserting join request: {err}");
            if err.to_string().contains("duplicate key") {
                AppError::AlreadyExistsError
            } else {
                AppError::DBInsertError
            }
        })?;
        Ok(())
    }

    /// Refresh a still-pending request with the latest signed details.
    pub async fn update_pending_join_request(
        pool: &PgPool,
        request: &NodeJoinRequest,
    ) -> Result<NodeJoinRequest, AppError> {
        sqlx::query(
            "UPDATE vhenncoin_join_requests
             SET network_identifier = $2, ip_address = $3, admin_port = $4,
                 requested_at = $5, request_signature = $6, stake_address = $7,
                 stake_amount = $8, updated_at = NOW()
             WHERE id = $1 AND status = 'pending'",
        )
        .bind(&request.id)
        .bind(&request.network_identifier)
        .bind(&request.ip_address)
        .bind(request.admin_port)
        .bind(request.requested_at)
        .bind(&request.request_signature)
        .bind(&request.stake_address)
        .bind(&request.stake_amount)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error refreshing join request: {err}");
            AppError::DBUpdateError
        })?;
        Self::get_join_request(pool, &request.id).await
    }

    pub async fn approve_join_request(
        pool: &PgPool,
        id: &str,
        serial_number: &str,
        certificate_signature: &str,
        issued_at: DateTime<Utc>,
    ) -> Result<NodeJoinRequest, AppError> {
        sqlx::query(
            "UPDATE vhenncoin_join_requests
             SET status = 'approved', cert_serial_number = $2, certificate_signature = $3,
                 issued_at = $4, decided_at = NOW(), updated_at = NOW()
             WHERE id = $1",
        )
        .bind(id)
        .bind(serial_number)
        .bind(certificate_signature)
        .bind(issued_at)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error approving join request: {err}");
            AppError::DBUpdateError
        })?;
        Self::get_join_request(pool, id).await
    }

    pub async fn reject_join_request(
        pool: &PgPool,
        id: &str,
        reason: &str,
    ) -> Result<NodeJoinRequest, AppError> {
        sqlx::query(
            "UPDATE vhenncoin_join_requests
             SET status = 'rejected', decision_reason = $2, decided_at = NOW(), updated_at = NOW()
             WHERE id = $1",
        )
        .bind(id)
        .bind(reason)
        .execute(pool)
        .await
        .map_err(|err| {
            log::error!("error rejecting join request: {err}");
            AppError::DBUpdateError
        })?;
        Self::get_join_request(pool, id).await
    }

    pub async fn touch_issued_at(
        pool: &PgPool,
        id: &str,
        issued_at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        sqlx::query("UPDATE vhenncoin_nodes SET issued_at = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(issued_at)
            .execute(pool)
            .await
            .map_err(|_| AppError::DBUpdateError)?;
        Ok(())
    }
}

use actix_web::{get, post, web, HttpRequest, HttpResponse, Responder};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::foundation::certificate::NodeCertificate;
use crate::foundation::keys;
use crate::foundation::models::{
    AddNodeReq, ApproveJoinReq, JoinRequestReq, RejectJoinReq, RevokeNodeReq,
};
use crate::foundation::service::FoundationService;
use crate::foundation::stake;
use crate::shared::auth::Claims;
use crate::shared::config::CONFIG;
use crate::shared::error::AppError;
use crate::shared::response::GenericResp;

fn ok<T: serde::Serialize>(data: T, message: &str) -> HttpResponse {
    HttpResponse::Ok().json(GenericResp {
        message: message.to_string(),
        server_message: None,
        data: Some(data),
    })
}

/// Foundation administration is restricted to platform admins. The auth
/// middleware has already validated the token and inserted the claims.
fn require_admin(claim: &Claims) -> Result<(), HttpResponse> {
    if claim.role != "ADMIN" {
        return Err(
            HttpResponse::Forbidden().json(GenericResp::<serde_json::Value> {
                message: "Admin only".to_string(),
                server_message: None,
                data: None,
            }),
        );
    }
    Ok(())
}

fn error(err: AppError) -> HttpResponse {
    let message = match &err {
        AppError::NotFoundError(_, _) => "Not found".to_string(),
        AppError::AlreadyExistsError => "Node is already registered".to_string(),
        AppError::BadRequestError(message) => message.clone(),
        AppError::UnauthorizedError => "You are not authorized".to_string(),
        other => {
            log::error!("foundation admin error: {other}");
            "Unable to complete the request".to_string()
        }
    };
    let mut status = match &err {
        AppError::NotFoundError(_, _) => HttpResponse::NotFound(),
        AppError::AlreadyExistsError | AppError::BadRequestError(_) => HttpResponse::BadRequest(),
        AppError::UnauthorizedError => HttpResponse::Unauthorized(),
        _ => HttpResponse::InternalServerError(),
    };
    status.json(GenericResp::<serde_json::Value> {
        message,
        server_message: None,
        data: None,
    })
}

#[get("/nodes")]
pub async fn list_nodes(pool: web::Data<PgPool>, claim: web::ReqData<Claims>) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::list_nodes(&pool).await {
        Ok(nodes) => ok(nodes, "Ok"),
        Err(err) => error(err),
    }
}

#[get("/nodes/{id}")]
pub async fn get_node(
    pool: web::Data<PgPool>,
    id: web::Path<String>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::get_node(&pool, &id.into_inner()).await {
        Ok(node) => ok(node, "Ok"),
        Err(err) => error(err),
    }
}

#[post("/nodes")]
pub async fn add_node(
    pool: web::Data<PgPool>,
    body: web::Json<AddNodeReq>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::add_node(&pool, body.into_inner()).await {
        Ok(response) => ok(response, "Node approved"),
        Err(err) => error(err),
    }
}

#[post("/nodes/{id}/revoke")]
pub async fn revoke_node(
    pool: web::Data<PgPool>,
    id: web::Path<String>,
    body: Option<web::Json<RevokeNodeReq>>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    let reason = body.and_then(|body| body.into_inner().reason);
    match FoundationService::revoke_node(&pool, &id.into_inner(), reason).await {
        Ok(response) => ok(response, "Node revoked"),
        Err(err) => error(err),
    }
}

#[get("/banned")]
pub async fn list_banned(pool: web::Data<PgPool>, claim: web::ReqData<Claims>) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::list_banned(&pool).await {
        Ok(nodes) => ok(nodes, "Ok"),
        Err(err) => error(err),
    }
}

#[get("/stats")]
pub async fn stats(pool: web::Data<PgPool>, claim: web::ReqData<Claims>) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::stats(&pool).await {
        Ok((approved, banned)) => ok(json!({ "approved": approved, "banned": banned }), "Ok"),
        Err(err) => error(err),
    }
}

/// Expose which Foundation public-key slots are populated (never private keys).
#[get("/keys")]
pub async fn list_keys(claim: web::ReqData<Claims>) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    let keys = keys::public_keys();
    ok(
        json!({
            "slots": 4,
            "configured": keys.len(),
            "public_keys": keys,
            "can_sign": !keys::private_keys().is_empty(),
        }),
        "Ok",
    )
}

/// Test-only certificate signing endpoint.
///
/// It signs a certificate with the first configured Foundation private key. It
/// is disabled in production so the private key never becomes an online API.
#[derive(Debug, Deserialize)]
pub struct DevSignReq {
    pub node_public_key: String,
    pub ip_address: String,
    pub serial_number: Option<String>,
    pub issued_at: Option<i64>,
}

#[post("/dev/certificate")]
pub async fn dev_sign_certificate(
    body: web::Json<DevSignReq>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    if std::env::var("APP_ENV")
        .unwrap_or_default()
        .eq_ignore_ascii_case("prod")
    {
        return error(AppError::UnauthorizedError);
    }

    let body = body.into_inner();
    let normalized = body.node_public_key.trim().to_ascii_lowercase();
    let network_identifier = match NodeCertificate::network_identifier_for(&normalized) {
        Ok(value) => value,
        Err(err) => return error(err),
    };
    let mut certificate = NodeCertificate {
        network_identifier,
        node_public_key: normalized,
        ip_address: body.ip_address,
        issued_at: body.issued_at.unwrap_or_else(|| Utc::now().timestamp()),
        serial_number: body
            .serial_number
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("{:016x}", rand::random::<u64>())),
        signature: String::new(),
    };
    match keys::sign_with_foundation(&certificate.payload()) {
        Ok((_, signature)) => {
            certificate.signature = signature;
            ok(certificate, "Certificate signed")
        }
        Err(err) => error(err),
    }
}

/// Public API error shape (the node join client only needs status/message).
fn join_error(err: AppError) -> HttpResponse {
    let message = match &err {
        AppError::BadRequestError(message) => message.clone(),
        other => {
            log::error!("foundation join request error: {other}");
            "Unable to process the join request".to_string()
        }
    };
    HttpResponse::BadRequest().json(json!({
        "status": "error",
        "message": message,
    }))
}

/// Node-facing join API: submit a signed request or poll for approval.
#[post("/join")]
pub async fn join(
    http: HttpRequest,
    pool: web::Data<PgPool>,
    body: web::Json<JoinRequestReq>,
) -> impl Responder {
    let source_ip = http.peer_addr().map(|addr| addr.ip().to_string());
    match FoundationService::submit_join_request(&pool, body.into_inner(), source_ip).await {
        Ok(response) => HttpResponse::Ok().json(response),
        Err(err) => join_error(err),
    }
}

/// Node-facing poll endpoint for an already-submitted request.
#[get("/join/{public_key}")]
pub async fn join_status(pool: web::Data<PgPool>, public_key: web::Path<String>) -> impl Responder {
    match FoundationService::join_status(&pool, &public_key.into_inner()).await {
        Ok(response) => HttpResponse::Ok().json(response),
        Err(err) => join_error(err),
    }
}

/// Public stake lookup used by a joining node before it requests approval.
#[get("/stake/{address}")]
pub async fn stake_status(address: web::Path<String>) -> impl Responder {
    match stake::fetch(&address.into_inner(), CONFIG.vhenncoin_chain_id).await {
        Ok(status) => HttpResponse::Ok().json(status),
        Err(err) => join_error(err),
    }
}

/// Admin: list pending and decided join requests.
#[get("/requests")]
pub async fn list_join_requests(
    pool: web::Data<PgPool>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    match FoundationService::list_join_requests(&pool).await {
        Ok(requests) => ok(requests, "Ok"),
        Err(err) => error(err),
    }
}

/// Admin: approve a pending request, sign its certificate and deliver it.
#[post("/requests/{id}/approve")]
pub async fn approve_join_request(
    pool: web::Data<PgPool>,
    id: web::Path<String>,
    body: Option<web::Json<ApproveJoinReq>>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    let options = body.map(web::Json::into_inner).unwrap_or_default();
    match FoundationService::approve_join_request(&pool, &id.into_inner(), options).await {
        Ok(response) => ok(response, "Node approved"),
        Err(err) => error(err),
    }
}

/// Admin: reject a pending request.
#[post("/requests/{id}/reject")]
pub async fn reject_join_request(
    pool: web::Data<PgPool>,
    id: web::Path<String>,
    body: Option<web::Json<RejectJoinReq>>,
    claim: web::ReqData<Claims>,
) -> impl Responder {
    if let Err(response) = require_admin(&claim) {
        return response;
    }
    let reason = body.and_then(|body| body.into_inner().reason);
    match FoundationService::reject_join_request(&pool, &id.into_inner(), reason).await {
        Ok(request) => ok(request, "Node request rejected"),
        Err(err) => error(err),
    }
}

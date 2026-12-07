//! VhennCoin Foundation admin: node approvals, certificates and revocations.
//!
//! Routes are mounted under `/api/v1/auth/admin/foundation` and require an
//! `ADMIN` role token:
//!
//! ```text
//! GET  /nodes              list approved/revoked nodes
//! GET  /nodes/{id}         fetch one node
//! POST /nodes              verify a pasted certificate signature, store the
//!                          node and push the certificate to its admin port
//! POST /nodes/{id}/revoke  sign a revocation, store it and deliver it to the
//!                          revoked node plus every other approved node
//! GET  /banned             revocation audit trail
//! GET  /stats              approved/banned counts
//! GET  /keys               configured public-key slots (never private keys)
//! POST /dev/certificate    test-only signing endpoint (disabled when
//!                          APP_ENV=prod)
//! ```
//!
//! The node-facing public scope additionally exposes `GET /stake/{address}`.
//! The Foundation uses `VHENNCOIN_CHAIN_API_URLS` (comma-separated) and
//! `VHENNCOIN_CHAIN_ID` to verify that a joining node's stake is confirmed on
//! chain before recording or approving its request.
//!
//! Foundation public keys come from the four hard-coded slots in [`keys`].
//! Test runs can override them with `FOUNDATION_PUBLIC_KEY_1..4` and sign with
//! `FOUNDATION_PRIVATE_KEY_1..4`.

pub mod certificate;
pub mod controller;
pub mod keys;
pub mod models;
pub mod repository;
pub mod service;
pub mod stake;

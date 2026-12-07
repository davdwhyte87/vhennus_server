//! Foundation-side validator stake verification.
//!
//! A joining node cannot sync the chain before it is approved, so the
//! Foundation verifies stake by querying the public `/stake/{address}` API of
//! one or more already-running nodes. Configure several independent nodes with
//! `VHENNCOIN_CHAIN_API_URLS` in production; responses are quorum-checked so a
//! single lying observer cannot approve a node that never staked.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::shared::config::CONFIG;
use crate::shared::error::AppError;

/// Minimum validator stake: 100,000 VHN, in base units (8 decimals).
pub const MIN_STAKE_BASE_UNITS: u128 = 100_000 * 100_000_000;

/// Address of the unspendable system stake wallet, derived from a fixed label
/// exactly as the node does. Funds sent anywhere else do not count as stake.
fn system_stake_address_hex() -> String {
    hex::encode(Sha256::digest(b"VHN_SYSTEM_STAKE_WALLET"))
}

/// Stake status returned by a node's `GET /stake/{address}` endpoint.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StakeStatus {
    pub address: String,
    pub chain_id: u64,
    #[serde(default)]
    pub synced: bool,
    /// Total ever paid into the system stake wallet by `address`.
    pub amount: String,
    /// Portion of `amount` that is included in a finalised block.
    pub confirmed_amount: String,
    pub minimum_stake: String,
    pub confirmed: bool,
    pub registered: bool,
    #[serde(default)]
    pub finalized_height: u64,
    #[serde(default)]
    pub head_height: u64,
    #[serde(default)]
    pub stake_height: Option<u64>,
    #[serde(default)]
    pub system_stake_address: String,
}

impl StakeStatus {
    pub fn confirmed_value(&self) -> u128 {
        self.confirmed_amount.parse().unwrap_or(0)
    }
}

/// Return the status reported by a strict majority of observers.
///
/// A single observer is a majority of one. With two observers that disagree
/// there is no majority, so the caller must not approve.
fn majority_status(statuses: &[StakeStatus]) -> Option<StakeStatus> {
    if statuses.is_empty() {
        return None;
    }

    let mut best: Option<(usize, &StakeStatus)> = None;
    for candidate in statuses {
        let key = (
            candidate.confirmed,
            candidate.registered,
            candidate.confirmed_value(),
        );
        let count = statuses
            .iter()
            .filter(|other| (other.confirmed, other.registered, other.confirmed_value()) == key)
            .count();
        if best
            .as_ref()
            .map(|(best_count, _)| count > *best_count)
            .unwrap_or(true)
        {
            best = Some((count, candidate));
        }
    }

    let (count, winner) = best.expect("statuses is non-empty");
    if count * 2 <= statuses.len() {
        None
    } else {
        Some(winner.clone())
    }
}

/// Query every configured chain observer and return the majority status.
///
/// The response is rejected when observers disagree without a majority, or
/// when an observer reports a different chain id, system stake wallet or
/// minimum stake. A single configured observer is trusted, which is appropriate
/// for a local development network.
pub async fn fetch(stake_address: &str, expected_chain_id: u64) -> Result<StakeStatus, AppError> {
    let stake_address = stake_address.trim().to_ascii_lowercase();
    let bytes = hex::decode(&stake_address)
        .map_err(|err| AppError::BadRequestError(format!("invalid stake_address hex: {err}")))?;
    if bytes.len() != 32 {
        return Err(AppError::BadRequestError(
            "stake_address must be a 32-byte address".to_string(),
        ));
    }

    let urls = &CONFIG.vhenncoin_chain_api_urls;
    if urls.is_empty() {
        return Err(AppError::BlockChainRequestError);
    }

    // Keep the whole lookup shorter than a node's join request timeout. The
    // observers are queried in parallel, so one dead observer cannot delay the
    // others.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| AppError::BlockChainRequestError)?;

    let expected_system_wallet = system_stake_address_hex();
    let expected_minimum = MIN_STAKE_BASE_UNITS.to_string();

    let requests = urls.iter().map(|base| {
        let url = format!("{}/stake/{}", base.trim_end_matches('/'), stake_address);
        let client = client.clone();
        async move {
            let response = client.get(&url).send().await;
            (url, response)
        }
    });

    let mut statuses = Vec::new();
    for (url, result) in futures::future::join_all(requests).await {
        match result {
            Ok(response) if response.status().is_success() => {
                match response.json::<StakeStatus>().await {
                    Ok(status)
                        if status.address.eq_ignore_ascii_case(&stake_address)
                            && status.chain_id == expected_chain_id
                            && status
                                .system_stake_address
                                .eq_ignore_ascii_case(&expected_system_wallet)
                            && status.minimum_stake == expected_minimum =>
                    {
                        statuses.push(status);
                    }
                    Ok(status) => log::warn!(
                        "chain API {url} is not a usable observer: address={} chain_id={} \
                         system_wallet={} minimum={}",
                        status.address,
                        status.chain_id,
                        status.system_stake_address,
                        status.minimum_stake
                    ),
                    Err(err) => log::warn!("chain API {url} returned invalid JSON: {err}"),
                }
            }
            Ok(response) => log::warn!("chain API {url} returned {}", response.status()),
            Err(err) => log::warn!("chain API {url} failed: {err}"),
        }
    }

    if statuses.is_empty() {
        return Err(AppError::BlockChainRequestError);
    }

    // Group by the fields that matter for approval. A lagging node may report a
    // lower confirmed amount, so require a majority rather than exact global
    // agreement.
    majority_status(&statuses).ok_or_else(|| {
        AppError::BadRequestError("chain observers disagree on the stake status".to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(confirmed: bool, registered: bool, amount: u128) -> StakeStatus {
        StakeStatus {
            address: "aa".repeat(32),
            chain_id: 4242,
            synced: true,
            amount: amount.to_string(),
            confirmed_amount: amount.to_string(),
            minimum_stake: MIN_STAKE_BASE_UNITS.to_string(),
            confirmed,
            registered,
            finalized_height: 10,
            head_height: 10,
            stake_height: Some(10),
            system_stake_address: system_stake_address_hex(),
        }
    }

    #[test]
    fn system_wallet_address_matches_node() {
        // Produced by `cargo run --example wallet -- system-wallet` in the node.
        assert_eq!(
            system_stake_address_hex(),
            "496c1e4f4721e6dea54379166b563a470324dec1b0e4bc7ee231197827201b43"
        );
    }

    #[test]
    fn quorum_requires_a_strict_majority() {
        let yes = status(true, false, MIN_STAKE_BASE_UNITS);
        let no = status(false, false, 0);

        assert!(majority_status(&[]).is_none());
        assert_eq!(majority_status(&[yes.clone()]).unwrap().confirmed, true);
        assert_eq!(
            majority_status(&[yes.clone(), yes.clone()])
                .unwrap()
                .confirmed,
            true
        );
        assert!(majority_status(&[yes.clone(), no.clone()]).is_none());
        assert_eq!(
            majority_status(&[yes.clone(), yes.clone(), no.clone()])
                .unwrap()
                .confirmed,
            true
        );
        assert_eq!(
            majority_status(&[yes, no.clone(), no]).unwrap().confirmed,
            false
        );
    }
}

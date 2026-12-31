//! Coordinator for the payout admin screens: signs admins in, receives block payouts bundles,
//! checks them with [`bundle::check_incoming`], persists them and hands them to the apps.
//!
//! Every 30 seconds it deletes the bundles that ended by its own clock and Electrum server
//! ([`payout_admin_core::past::end_bundles`]) and moves their 6-deep transactions to its Past list,
//! which it keeps forever. A deletion here never forces an app to delete its copy.
//!
//! The coordinator does not broadcast, does not refuse a fee coin that two PSBTs share, stores no
//! false-claim report and does not show Pending or Past. The apps read those facts from Bitcoin
//! themselves.
mod auth;
pub(crate) mod blockchain;
mod database;
mod handlers;
#[cfg(test)]
mod tests;
use crate::error::{AppError, Result};
use bitcoin::{OutPoint, TxOut};
use database::Database;
use payout_admin_core::{
    bundle::{self, BundleError, BundleId, PsbtFacts, StoredBundle},
    past,
    wire::*,
    Deployment,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use std::time::{Duration, SystemTime};

fn deadline(time: SystemTime, length: Duration) -> Result<SystemTime> {
    let end = time
        .checked_add(length)
        .ok_or_else(|| bad("time out of range"))?;

    unix_seconds::moment(unix_seconds::seconds(end).map_err(internal)?).map_err(bad)
}

fn bad(error: impl std::fmt::Display) -> AppError {
    AppError::BadRequest(error.to_string())
}

fn internal(error: impl Into<anyhow::Error>) -> AppError {
    AppError::Internal(error.into())
}

/// Maps a refused upload to its HTTP answer. If the inputs could not be checked against Bitcoin,
/// then the answer is retryable (503); otherwise the upload itself is invalid.
fn refused(error: BundleError) -> AppError {
    match error {
        BundleError::ChainUnavailable(_) | BundleError::UnknownInput { .. } => {
            AppError::Unavailable(error.to_string())
        }
        BundleError::TransactionChanged(_) => AppError::Conflict(error.to_string()),
        other => bad(other),
    }
}

/// Signs admins in and, for one deployment, keeps every block payouts bundle that an app uploaded,
/// merged with all signatures that any upload carried.
///
/// Shared by the coordinator routes and the background job that reloads the ASM history every
/// 30 seconds. Holds the verified ASM history, signer roster, storage and sign-in sessions.
pub struct Service {
    public_origin: String,
    deployment: tokio::sync::watch::Sender<Arc<Deployment>>,
    database: Arc<dyn Database>,
    blockchain: Arc<dyn blockchain::Blockchain>,
    auth: tokio::sync::Mutex<auth::Sessions>,
    challenge_ttl: Duration,
    session_ttl: Duration,
}

impl Service {
    fn deployment(&self) -> Arc<Deployment> {
        self.deployment.borrow().clone()
    }

    /// Every bundle the coordinator holds, expired ones included.
    async fn list(&self) -> Result<Vec<BundleFile>> {
        self.database.list().await
    }

    /// The Past list, kept forever.
    async fn past(&self) -> Result<Vec<PastTransaction>> {
        self.database.past().await
    }

    /// Takes an uploaded bundle in through [`bundle::check_incoming`], merges it into the stored
    /// copy, persists the result and returns it.
    ///
    /// Invariants checked here: if a bundle is stored, then it passed `check_incoming` against
    /// this coordinator's Electrum server; if a stored PSBT is replaced, then only signatures were
    /// added and the creation timestamp did not move back. A valid upload is never refused: the
    /// only refusals are invalid input and a retryable 503 while Bitcoin cannot be asked.
    async fn receive(&self, file: BundleFile, now: SystemTime) -> Result<BundleFile> {
        let deployment = self.deployment();
        let mut outputs = self.blockchain.outputs(file.input_outpoints()).await?;
        let upload = bundle::check_incoming(&deployment, file, now, &mut outputs, |_| None)
            .map_err(refused)?
            .bundle;

        self.database.save(&deployment, &upload, now).await
    }

    /// Applies the deletion rule to every stored bundle at `now`: deletes the bundles that ended
    /// and moves their 6-deep transactions to Past ([`past::end_bundles`]). Asks Electrum only
    /// about transactions outside its Past list, once per transaction, and uses the same facts
    /// for the move. A bundle whose creation timestamp changed stays until the next pass.
    async fn delete_ended(&self, now: SystemTime) -> Result<()> {
        let mut bundles = Vec::new();
        for file in self.database.list().await? {
            match StoredBundle::from_file(&file) {
                Ok(bundle) => bundles.push((file.created_at, bundle)),
                Err(error) => tracing::warn!(%error, "cannot parse stored bundle; kept"),
            }
        }

        if bundles.is_empty() {
            return Ok(());
        }

        let past: BTreeMap<_, _> = self
            .past()
            .await?
            .into_iter()
            .map(|entry| (entry.txid, entry.final_facts()))
            .collect();

        let checks = past::confirmation_checks(
            bundles.iter().flat_map(|(_, bundle)| bundle.chain_checks()),
            |txid| past.contains_key(txid),
        );
        let mut facts = past;

        if !checks.is_empty() {
            facts.extend(self.blockchain.facts(checks).await?);
        }

        let classified: database::Classified = bundles
            .iter()
            .map(|(timestamp, bundle)| {
                let status = bundle.classify(now, |txid| {
                    let chain = facts.get(txid).copied().unwrap_or_default();

                    PsbtFacts {
                        confirmations: chain.confirmations,
                        conflict_confirmations: chain.conflict_confirmations,
                        fully_signed: false,
                    }
                });

                (bundle.id(), (*timestamp, status))
            })
            .collect();

        if classified.values().any(|(_, status)| status.ended) {
            let ending = self.database.end(&classified, &facts).await?;

            if !ending.deleted.is_empty() {
                tracing::info!(
                    deleted = ending.deleted.len(),
                    final_past_transactions = ending.past.len(),
                    "deleted ended block payouts bundles"
                );
            }
        }

        Ok(())
    }

    /// Reloads the N/N history from ASM. A failed reload keeps the previous configuration.
    async fn refresh_deployment(&self, url: &str, roster: &payout_admin_core::SignerRoster) {
        match fetch_deployment(url, roster).await {
            Ok(deployment) => {
                self.deployment.send_replace(Arc::new(deployment));
            }
            Err(error) => {
                tracing::warn!(%error, "ASM refresh failed; keeping previous payout configuration")
            }
        }
    }
}

/// How often the coordinator tries ASM at startup before it refuses to start.
const STARTUP_ASM_ATTEMPTS: u32 = 5;

/// Pause between startup attempts to reach ASM.
const STARTUP_ASM_RETRY_DELAY: Duration = Duration::from_secs(2);

async fn fetch_deployment(
    url: &str,
    roster: &payout_admin_core::SignerRoster,
) -> anyhow::Result<Deployment> {
    use crate::infrastructure::asm_rpc::{decode_bridge_state, fetch_anchor_state};
    let anchor = fetch_anchor_state(url).await.map_err(anyhow::Error::msg)?;
    let bridge = decode_bridge_state(&anchor).map_err(anyhow::Error::msg)?;

    Ok(Deployment::load(roster, bridge.operators())?)
}

/// Starts the payout routes and the ASM refresh worker when signers.toml is configured.
pub async fn router(
    config: &crate::config::Config,
    pool: Option<sqlx::PgPool>,
) -> anyhow::Result<axum::Router> {
    let Some(path) = &config.payout_signers_path else {
        return Ok(axum::Router::new());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| anyhow::anyhow!("cannot read signers.toml at {path}: {error}"))?;
    let roster = payout_admin_core::SignerRoster::from_toml(&text)?;
    let url = config.strata_admin_state_rpc_url.clone();
    let mut attempt = 1;
    let deployment = loop {
        match fetch_deployment(&url, &roster).await {
            Ok(deployment) => break deployment,
            Err(error) if attempt < STARTUP_ASM_ATTEMPTS => {
                tracing::warn!(%error, attempt, "Cannot load payout configuration from ASM; retrying");
                tokio::time::sleep(STARTUP_ASM_RETRY_DELAY).await;
                attempt += 1;
            }
            Err(error) => {
                return Err(error.context("cannot load payout configuration from ASM"));
            }
        }
    };
    let database: Arc<dyn Database> = match pool {
        Some(pool) => Arc::new(database::Postgres(pool)),
        None => Arc::new(database::InMemory::default()),
    };
    let Some(public_url) = &config.payout_admin_public_url else {
        tracing::error!("PAYOUT_ADMIN_PUBLIC_URL is required; payout admin routes are disabled");
        return Ok(axum::Router::new());
    };
    let public_url = reqwest::Url::parse(public_url)?;
    anyhow::ensure!(
        matches!(public_url.scheme(), "https" | "http") && public_url.host().is_some(),
        "PAYOUT_ADMIN_PUBLIC_URL must be an HTTP(S) address"
    );
    let service = Arc::new(Service {
        public_origin: public_url.origin().ascii_serialization(),
        deployment: tokio::sync::watch::channel(Arc::new(deployment)).0,
        database,
        blockchain: Arc::new(blockchain::Electrum::new(&config.payout_electrum_url)),
        auth: Default::default(),
        challenge_ttl: Duration::from_millis(config.auth_challenge_ttl_ms),
        session_ttl: Duration::from_millis(config.auth_session_ttl_ms),
    });
    let worker = service.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;

            worker.refresh_deployment(&url, &roster).await;

            if let Err(error) = worker.delete_ended(SystemTime::now()).await {
                tracing::warn!(%error, "cannot delete ended bundles now; trying again later");
            }
        }
    });

    Ok(handlers::router(service))
}

//! Look up how bundles ended, so that an app can still show it if its own ASM node deleted the old
//! states. The app shows these outcomes as "unverified".
use std::{
    collections::BTreeSet,
    time::{Duration, SystemTime},
};

use anyhow::{anyhow, Result};
use asm_admin_core::{
    bundle::{check_incoming, Bundle, BundleFile},
    lookup::{fetch_newest, look_up_all, Newest, Nodes},
};
use bdk_electrum::electrum_client::ElectrumApi;
use bitcoin::{hashes::sha256, BlockHash, Network};
use serde_json::Value;

use super::database::Database;
use crate::{error::AppError, infrastructure::asm_rpc, payout_admin::blockchain::Electrum};

const PAUSE_BETWEEN_PASSES: Duration = Duration::from_secs(30);

struct OwnNodes {
    asm_rpc_url: String,
    electrum: Electrum,
}

pub(super) struct OutcomeJob<Source> {
    pub(super) nodes: Source,
    pub(super) database: Database,
    pub(super) network: Network,
    /// The bundles that were looked up at this newest block.
    pub(super) looked_up: Option<(BlockHash, BTreeSet<sha256::Hash>)>,
}

impl Nodes for OwnNodes {
    async fn ask_asm(&self, method: &'static str, parameters: Value) -> Result<Value, String> {
        asm_rpc::rpc_call(&self.asm_rpc_url, method, parameters).await
    }

    async fn block_at(&self, height: u32) -> Result<BlockHash, String> {
        self.electrum
            .with_client(move |client| {
                client
                    .block_header(height as usize)
                    .map(|header| header.block_hash())
                    .map_err(|error| AppError::Unavailable(format!("Electrum: {error}")))
            })
            .await
            .map_err(|error| error.to_string())
    }
}

/// Never returns. A failed pass is tried again after the usual pause.
pub(crate) async fn run(
    asm_rpc_url: String,
    electrum_url: String,
    database: Database,
    network: Network,
) {
    let mut job = OutcomeJob {
        nodes: OwnNodes {
            asm_rpc_url,
            electrum: Electrum::new(&electrum_url),
        },
        database,
        network,
        looked_up: None,
    };
    let mut last_failure = None;

    loop {
        let failure = job
            .save_outcomes()
            .await
            .err()
            .map(|error| format!("{error:#}"));

        // A failure that lasts for hours is one warning and not one per pass.
        if failure != last_failure {
            match &failure {
                Some(error) => tracing::warn!(%error, "cannot look up ASM outcomes; trying again"),
                None => tracing::info!("looking up ASM outcomes works again"),
            }
        }

        last_failure = failure;
        tokio::time::sleep(PAUSE_BETWEEN_PASSES).await;
    }
}

impl<Source: Nodes> OutcomeJob<Source> {
    /// Look up every bundle without a final outcome once per newest block, and save what the
    /// current chain shows. So if a reorganization changed an outcome that is not final, then the
    /// new one replaces it. If one bundle fails, then the others are still saved.
    pub(super) async fn save_outcomes(&mut self) -> Result<()> {
        let newest = fetch_newest(&self.nodes)
            .await
            .map_err(anyhow::Error::msg)?;
        let mut done = self
            .looked_up
            .take()
            .filter(|(block, _)| *block == newest.block)
            .map(|(_, done)| done)
            .unwrap_or_default();
        let result = self.look_up_missing(&newest, &mut done).await;
        self.looked_up = Some((newest.block, done));

        result
    }

    async fn look_up_missing(
        &self,
        newest: &Newest,
        done: &mut BTreeSet<sha256::Hash>,
    ) -> Result<()> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs();
        let mut failure = Ok(());
        let mut bundles = vec![];

        for body in self
            .database
            .without_final_outcome(newest.state.height)
            .await?
        {
            match self.check(&body, newest, now) {
                Ok(bundle) if done.contains(&bundle.id()) => {}
                Ok(bundle) => bundles.push(bundle),
                Err(error) => failure = Err(error.context("a stored bundle is invalid")),
            }
        }

        if bundles.is_empty() {
            return failure;
        }

        let found = look_up_all(&self.nodes, newest, bundles, now)
            .await
            .map_err(anyhow::Error::msg)?;

        for (bundle, seen) in found {
            match seen {
                Ok(seen) => {
                    self.database
                        .set_outcome(
                            &bundle.id().to_string(),
                            seen.and_then(|seen| seen.outcome()),
                        )
                        .await?;
                    done.insert(bundle.id());
                }
                Err(error) => failure = Err(anyhow!(error)),
            }
        }

        failure
    }

    fn check(&self, body: &str, newest: &Newest, now: u64) -> Result<Bundle> {
        let file = BundleFile::from_json(body)?;

        Ok(check_incoming(file, self.network, now, &newest.state.authorities)?.bundle)
    }
}

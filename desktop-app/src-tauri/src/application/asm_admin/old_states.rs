//! After a restart, a few old ASM states show how a bundle ended. Until an outcome is final, the
//! app looks it up again after each new block, because a reorganization can still change it.
use std::sync::Arc;

use asm_admin_core::{
    bundle::Bundle,
    lookup::{fetch_newest, look_up_all, Nodes},
    status::Observation,
};
use bdk_electrum::electrum_client::{Client, ElectrumApi};
use bitcoin::BlockHash;
use serde_json::Value;
use tokio::{sync::OnceCell, task::spawn_blocking};

use super::{pairs::now, AsmAdminState, Authority, LocalDatabase};
use crate::infrastructure::{asm_status_rpc::rpc_call, node_config_store::connect_electrum};

/// The nodes and their newest block when a bundle was looked up.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct LookedUp {
    asm: String,
    electrum: String,
    block: BlockHash,
}

struct OwnNodes {
    asm: String,
    electrum: String,
    client: OnceCell<Arc<Client>>,
}

impl Nodes for OwnNodes {
    async fn ask_asm(&self, method: &'static str, parameters: Value) -> Result<Value, String> {
        rpc_call(&self.asm, method, parameters).await
    }

    async fn block_at(&self, height: u32) -> Result<BlockHash, String> {
        let client = self
            .client
            .get_or_try_init(|| async {
                let url = self.electrum.clone();

                spawn_blocking(move || connect_electrum(&url))
                    .await
                    .map_err(|error| error.to_string())?
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            })
            .await?
            .clone();

        spawn_blocking(move || client.block_header(height as usize))
            .await
            .map_err(|error| error.to_string())?
            .map(|header| header.block_hash())
            .map_err(|error| error.to_string())
    }
}

impl LocalDatabase {
    fn to_look_up(&self) -> Vec<(Bundle, Option<LookedUp>)> {
        self.held
            .values()
            .filter(|held| held.observation.needs_lookup())
            .map(|held| (held.bundle.clone(), held.looked_up.clone()))
            .collect()
    }

    /// If missing states leave the outcome open, then the app keeps what it holds.
    /// The app applies `observe` with the newest state before it shows any status.
    fn take_outcomes(
        &mut self,
        looked_up: &LookedUp,
        found: Vec<(Bundle, Result<Option<Observation>, String>)>,
    ) -> bool {
        let mut changed = false;

        for (bundle, seen) in found {
            let Some(held) = self
                .held
                .get_mut(&bundle.id().to_string())
                .filter(|held| held.observation.needs_lookup())
            else {
                continue;
            };

            match seen {
                Ok(seen) => {
                    held.looked_up = Some(looked_up.clone());

                    if let Some(seen) = seen.filter(Observation::is_over) {
                        changed |= seen.outcome() != held.observation.outcome();
                        held.observation = seen;
                    }
                }
                Err(error) => tracing::debug!(%error, "outcome lookup failed"),
            }
        }

        changed
    }
}

impl AsmAdminState {
    fn own_nodes(&self) -> Result<OwnNodes, String> {
        let config = self.config()?;

        Ok(OwnNodes {
            asm: config.strata_rpc_url().into(),
            electrum: config.electrum_url().into(),
            client: OnceCell::new(),
        })
    }

    /// Look up every bundle of the role that is over and has no final outcome, once per newest
    /// block. Return whether an outcome changed.
    ///
    /// If a lookup is slow or hangs, then local work and the bundle list do not wait for it. The
    /// pass never takes `reads` and holds `store` during none of its calls.
    pub async fn look_up_outcomes(&self, authority: Authority) -> Result<bool, String> {
        let Ok(_pass) = self.lookup.try_lock() else {
            return Ok(false);
        };
        let nodes = self.own_nodes()?;
        let (signer, bundles) = {
            let store = self.store.lock().await;
            let bundles = store.roles.get(&authority).map(LocalDatabase::to_look_up);

            (store.signer, bundles.unwrap_or_default())
        };

        if bundles.is_empty() {
            return Ok(false);
        }

        let newest = fetch_newest(&nodes).await?;
        let looked_up = LookedUp {
            asm: nodes.asm.clone(),
            electrum: nodes.electrum.clone(),
            block: newest.block,
        };
        let bundles: Vec<_> = bundles
            .into_iter()
            .filter(|(_, previous)| previous.as_ref() != Some(&looked_up))
            .map(|(bundle, _)| bundle)
            .collect();

        if bundles.is_empty() {
            return Ok(false);
        }

        let found = look_up_all(&nodes, &newest, bundles, now()).await?;
        let mut store = self.store.lock().await;
        let current = self.own_nodes()?;

        if store.signer != signer
            || current.asm != looked_up.asm
            || current.electrum != looked_up.electrum
        {
            return Err("The signer or the node configuration changed".into());
        }

        Ok(store
            .roles
            .get_mut(&authority)
            .is_some_and(|database| database.take_outcomes(&looked_up, found)))
    }
}

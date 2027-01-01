//! One instance per app. Disconnecting a wallet or signing out never clears a database.

pub(super) mod child;
mod local_database;
pub(super) mod locks;
mod overview;
mod pairs;
mod send;
mod sync;

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

pub use asm_admin_core::bundle::SignatureFile;
use asm_admin_core::state::AsmState;
use bitcoin::{secp256k1::PublicKey, Network};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::{
    application::wallet_session::WalletSession,
    domain::authority::Authority,
    infrastructure::{
        admin_wallet::EnvelopeKeyCache, asm_status_rpc, node_config_store::NodeConfig,
    },
};
pub use child::RaisePreview;
use local_database::{LocalDatabase, Refresh};
pub use overview::{BundleView, Overview, Target, UnknownUpdate};
pub use pairs::{Delivery, OwnSend};
pub use send::SendPreview;
pub use sync::{Refusal, Sync, SyncError};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub bundle_id: String,
    pub left_out: Vec<OmittedSignature>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OmittedSignature {
    pub bundle_id: String,
    pub signer_pubkey: String,
    pub reason: &'static str,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelTarget {
    pub update_id: u32,
    pub action_hex: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedCancel {
    pub seq_no: String,
    pub action_hex: String,
}

#[derive(Default)]
struct Store {
    signer: Option<PublicKey>,
    roles: HashMap<Authority, LocalDatabase>,
}

pub struct AsmAdminState {
    network: Network,
    config: Arc<RwLock<NodeConfig>>,
    wallet: WalletSession,
    envelopes: EnvelopeKeyCache,
    store: Mutex<Store>,
    reads: Mutex<()>,
    sync: Mutex<()>,
    delivery: Mutex<()>,
}

impl AsmAdminState {
    pub fn new(network: Network, config: Arc<RwLock<NodeConfig>>, wallet: WalletSession) -> Self {
        Self {
            network,
            config,
            wallet,
            envelopes: EnvelopeKeyCache::default(),
            store: Mutex::default(),
            reads: Mutex::default(),
            sync: Mutex::default(),
            delivery: Mutex::default(),
        }
    }

    /// The key selected at membership check, independent of any coordinator credentials.
    pub async fn select_signer(&self, pubkey: &str) -> Result<(), String> {
        let mut store = self.store.lock().await;
        let selected = pubkey.parse().ok();

        if store.signer != selected {
            for database in store.roles.values_mut() {
                for held in database.held.values_mut() {
                    held.own_sends.clear();
                    held.check_error = (!held.bundle.sent_reveals().is_empty())
                        .then(|| local_database::CHECKING.into());
                }
            }
        }

        store.signer = selected;

        store
            .signer
            .map(|_| ())
            .ok_or_else(|| "Invalid wallet public key".into())
    }

    pub async fn signed_in(&self, authority: Authority) {
        // An older upload must finish before we queue everything again.
        let _pass = self.sync.lock().await;
        let mut store = self.store.lock().await;

        if let Some(database) = store.roles.get_mut(&authority) {
            for held in database.held.values_mut() {
                held.queued = true;
            }
        }
    }

    fn config(&self) -> Result<NodeConfig, String> {
        self.config
            .read()
            .map(|config| config.clone())
            .map_err(|error| error.to_string())
    }

    /// Lock before starting the RPC. A slow poll cannot overwrite a more recent observation.
    async fn read(&self) -> Result<AsmState, String> {
        asm_status_rpc::fetch_state(self.config()?.strata_rpc_url()).await
    }

    async fn local<T>(
        &self,
        authority: Authority,
        action: impl FnOnce(&mut LocalDatabase, &Refresh<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let _read = self.reads.lock().await;
        let signer = self.store.lock().await.signer;
        let state = self.read().await?;
        let mut store = self.store.lock().await;

        if store.signer != signer {
            return Err("The signer changed".into());
        }

        let (database, read) = store.refresh(self.network, authority, &state)?;

        let result = action(database, &read);
        self.wallet.pairs.update(database);

        result
    }

    pub async fn overview(&self, authority: Authority) -> Result<Overview, String> {
        let unavailable = match self.wallet.current() {
            Some(wallet) if wallet.network() == self.network => {
                wallet.sync_status().last_error.map(|error| error.message)
            }
            _ => Some("Connect the Admin Wallet".into()),
        };
        self.local(authority, |database, read| {
            let mut overview = database.overview(read, authority);

            if let Some(reason) = unavailable {
                for bundle in &mut overview.bundles {
                    if bundle.status == asm_admin_core::status::Status::Approved {
                        bundle.send_unavailable = Some(reason.clone());
                    }

                    bundle.can_send = false;

                    for send in &mut bundle.own_sends {
                        send.can_raise = false;
                    }
                }
            }

            Ok(overview)
        })
        .await
    }

    pub async fn next_seq_no(&self, authority: Authority) -> Result<u64, String> {
        self.local(authority, |database, read| database.next_number(read))
            .await
    }

    pub async fn create(
        &self,
        authority: Authority,
        number: u64,
        action_hex: String,
        signature: SignatureFile,
    ) -> Result<String, String> {
        self.local(authority, |database, read| {
            database.create(read, None, number, action_hex, signature)
        })
        .await
    }

    pub async fn sign(
        &self,
        authority: Authority,
        id: &str,
        signature: SignatureFile,
    ) -> Result<String, String> {
        self.local(authority, |database, read| {
            database.sign(read, id, signature)
        })
        .await
    }

    pub async fn import_bundle(
        &self,
        authority: Authority,
        text: &str,
    ) -> Result<ImportResult, String> {
        self.local(authority, |database, read| database.import(read, text))
            .await
    }

    /// Export also works when the ASM is unreachable.
    pub async fn export_bundle(&self, authority: Authority, id: &str) -> Result<String, String> {
        let store = self.store.lock().await;
        let database = store.roles.get(&authority).ok_or("Bundle not found")?;

        Ok(database.get(id)?.bundle.to_file().to_json())
    }

    pub async fn prepare_cancel(
        &self,
        authority: Authority,
        target: &CancelTarget,
    ) -> Result<PreparedCancel, String> {
        self.local(authority, |database, read| {
            database.prepare_cancel(read, target)
        })
        .await
    }

    pub async fn cancel(
        &self,
        authority: Authority,
        target: &CancelTarget,
        number: u64,
        action_hex: String,
        signature: SignatureFile,
    ) -> Result<String, String> {
        self.local(authority, |database, read| {
            database.create(read, Some(target), number, action_hex, signature)
        })
        .await
    }
}

impl Store {
    fn refresh<'a>(
        &mut self,
        network: Network,
        authority: Authority,
        state: &'a AsmState,
    ) -> Result<(&mut LocalDatabase, Refresh<'a>), String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_secs();
        let signer = self
            .signer
            .ok_or("Select a wallet before choosing a role")?;
        let read = Refresh::new(network, authority, signer, state, now)?;
        let database = self.roles.entry(authority).or_default();
        database.refresh(&read)?;

        Ok((database, read))
    }
}

#[cfg(test)]
mod tests;

//! One instance per app. Disconnecting a wallet or signing out never clears a database.

mod local_database;
mod overview;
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
    application::{orchestrator_auth, wallet_session::WalletSession},
    domain::authority::Authority,
    infrastructure::{
        admin_wallet::EnvelopeKeyCache, asm_status_rpc, node_config_store::NodeConfig,
    },
};
use local_database::{LocalDatabase, Refresh};
pub use overview::{BundleView, Overview, Target};
pub use send::{OwnSend, SendPreview};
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
}

impl AsmAdminState {
    pub fn new(network: Network, config: Arc<RwLock<NodeConfig>>, wallet: WalletSession) -> Self {
        Self {
            network,
            config,
            wallet,
            envelopes: EnvelopeKeyCache::default(),
            store: Mutex::default(),
        }
    }

    /// The key selected at membership check, independent of any coordinator credentials.
    pub async fn select_signer(&self, pubkey: &str) -> Result<(), String> {
        let mut store = self.store.lock().await;
        store.signer = pubkey.parse().ok();

        store
            .signer
            .map(|_| ())
            .ok_or_else(|| "Invalid wallet public key".into())
    }

    pub async fn signed_in(&self, authority: Authority) {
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
        let mut store = self.store.lock().await;
        let state = self.read().await?;
        let (database, read) = store.refresh(self.network, authority, &state)?;

        action(database, &read)
    }

    pub async fn overview(
        &self,
        authority: Authority,
        base_url: Option<&str>,
    ) -> Result<Overview, String> {
        let mut store = self.store.lock().await;
        let state = self.read().await?;
        let (database, read) = store.refresh(self.network, authority, &state)?;
        let sync = match base_url {
            None => Sync::default(),
            Some(url) => match orchestrator_auth::authenticated_client_for(url, authority.as_str())
            {
                Ok(client) => database.synchronize(&read, &client).await,
                Err(message) => Sync::signed_out(message),
            },
        };

        Ok(database.overview(&read, authority, sync))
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
        id: &str,
    ) -> Result<PreparedCancel, String> {
        self.local(authority, |database, read| {
            database.prepare_cancel(read, id)
        })
        .await
    }

    pub async fn cancel(
        &self,
        authority: Authority,
        target_id: &str,
        number: u64,
        action_hex: String,
        signature: SignatureFile,
    ) -> Result<String, String> {
        self.local(authority, |database, read| {
            database.create(read, Some(target_id), number, action_hex, signature)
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

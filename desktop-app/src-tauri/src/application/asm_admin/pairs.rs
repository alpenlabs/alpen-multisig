use asm_admin_core::status::Status;
use bdk_electrum::electrum_client::GetHistoryRes;
use bitcoin::{consensus::encode::serialize_hex, OutPoint, Transaction, Txid};
use serde::Serialize;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use super::{local_database::Held, locks::own_commit, AsmAdminState, Authority};
use crate::{
    application::{
        tx_broadcaster::{broadcast_single_with_fallback, FailureKind, TxBroadcaster, TxOutcome},
        wallet_service::WalletService,
    },
    infrastructure::{
        bitcoin_rpc::{BitcoinRpcClient, HttpBitcoinRpcClient, RpcFailureKind},
        electrum_broadcaster::ElectrumBroadcaster,
        node_broadcaster::NodeBroadcaster,
        node_config_store::NodeConfig,
        tx_lookups::script_history,
    },
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Delivery {
    Mined { height: u32 },
    Mempool,
    Missing,
    Refused { reason: String },
    Unknown { reason: String },
}

impl Delivery {
    pub(super) fn refused(&self) -> bool {
        matches!(self, Self::Refused { .. })
    }

    fn from_history(id: Txid, history: &[GetHistoryRes]) -> Self {
        match history.iter().find(|entry| entry.tx_hash == id) {
            Some(entry) if 0 < entry.height => Self::Mined {
                height: entry.height as u32,
            },
            Some(_) => Self::Mempool,
            None => Self::Missing,
        }
    }

    fn absent(&self) -> bool {
        matches!(self, Self::Missing | Self::Refused { .. })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnSend {
    pub commit_txid: String,
    pub reveal_txid: String,
    pub child_txid: Option<String>,
    pub commit: Delivery,
    pub reveal: Delivery,
    pub child: Delivery,
    pub package_refused: bool,
    pub checked_at_unix_seconds: u64,
    pub can_raise: bool,
    pub save_bundle: bool,
    #[serde(skip)]
    pub(super) commit_tx: Arc<Transaction>,
    #[serde(skip)]
    pub(super) child_tx: Option<Arc<Transaction>>,
}

pub(super) struct Sources {
    pub singles: Vec<Arc<dyn TxBroadcaster>>,
    pub node: Arc<dyn BitcoinRpcClient>,
}

impl Sources {
    pub fn new(config: &NodeConfig) -> Self {
        let node = Arc::new(HttpBitcoinRpcClient::new(
            config.btc_rpc_url(),
            config.btc_rpc_user(),
            config.btc_rpc_pass(),
        ));
        let singles: Vec<Arc<dyn TxBroadcaster>> = vec![
            Arc::new(ElectrumBroadcaster::new(config.electrum_url())),
            Arc::new(NodeBroadcaster::new(node.clone())),
        ];

        Self { singles, node }
    }

    async fn single(&self, wallet: &WalletService, transaction: &Transaction) -> Delivery {
        match broadcast_single_with_fallback(&self.singles, &serialize_hex(transaction)).await {
            Ok(()) => {
                wallet.record_broadcast(transaction).await;

                Delivery::Mempool
            }
            // Some Electrum servers omit Core's error code. If Core explicitly
            // refuses the fee, then a code-less relay error must not hide it.
            Err(error)
                if error.outcome == TxOutcome::Rejected
                    || error.errors.iter().any(|source| {
                        source.kind == FailureKind::Rejected
                            && source.message.to_ascii_lowercase().contains("fee")
                    }) =>
            {
                Delivery::Refused {
                    reason: error.message(),
                }
            }
            Err(error) => Delivery::Unknown {
                reason: error.message(),
            },
        }
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl OwnSend {
    pub(super) fn new(
        commit: Arc<Transaction>,
        reveal: &Transaction,
        child: Option<Arc<Transaction>>,
    ) -> Self {
        Self {
            commit_txid: commit.compute_txid().to_string(),
            reveal_txid: reveal.compute_txid().to_string(),
            child_txid: child
                .as_ref()
                .map(|transaction| transaction.compute_txid().to_string()),
            commit: Delivery::Missing,
            reveal: Delivery::Missing,
            child: Delivery::Missing,
            package_refused: false,
            checked_at_unix_seconds: now(),
            can_raise: false,
            save_bundle: false,
            commit_tx: commit,
            child_tx: child,
        }
    }

    // If approval lapses or the commit was refused, then no retry is allowed.
    pub(super) fn may_retry(&self, approved: bool) -> bool {
        approved && self.open() && !self.commit.refused()
    }

    fn open(&self) -> bool {
        !matches!(self.reveal, Delivery::Mined { .. })
    }

    pub(super) fn actions(&mut self, approved: bool) {
        self.can_raise = approved
            && self.open()
            && matches!(self.commit, Delivery::Mempool | Delivery::Mined { .. })
            && !matches!(self.reveal, Delivery::Unknown { .. });
    }

    pub(super) async fn deliver(
        &mut self,
        wallet: &WalletService,
        sources: &Sources,
        reveal: &Transaction,
        raising: bool,
    ) {
        self.checked_at_unix_seconds = now();

        if self.commit.absent() {
            self.commit = sources.single(wallet, &self.commit_tx).await;
        }

        if !matches!(self.commit, Delivery::Mempool | Delivery::Mined { .. }) {
            return;
        }

        if self.reveal.absent() && !raising {
            self.reveal = sources.single(wallet, reveal).await;
        }

        let Some(child) = self.child_tx.as_deref() else {
            return;
        };

        if self.reveal == Delivery::Mempool && self.child.absent() {
            self.package_refused = false;
            self.child = sources.single(wallet, child).await;
        } else if (raising && self.reveal.absent())
            || matches!(&self.reveal, Delivery::Refused { reason } if reason.to_ascii_lowercase().contains("fee"))
        {
            // If relay refuses the reveal for its fee, then submit only the reveal and child.
            match sources
                .node
                .submit_package(&[serialize_hex(reveal), serialize_hex(child)])
                .await
            {
                Ok(()) => {
                    wallet.record_broadcast(reveal).await;
                    wallet.record_broadcast(child).await;
                    self.reveal = Delivery::Mempool;
                    self.child = Delivery::Mempool;
                    self.package_refused = false;
                }
                Err(error) => {
                    let reason = format!("Bitcoin node: {}", error.message);
                    self.package_refused = error.kind == RpcFailureKind::Answered;
                    self.child = if self.package_refused {
                        Delivery::Refused { reason }
                    } else {
                        Delivery::Unknown { reason }
                    };
                    self.reveal = self.child.clone();
                }
            }
        }
    }
}

impl Held {
    pub(super) fn can_send(&self, height: u32) -> bool {
        self.observation.status() == Status::Approved
            && self.checked
            && self.own_sends.iter().all(|send| match send.reveal {
                Delivery::Mined { height: mined } => mined <= height,
                _ => send.commit.refused() || send.package_refused,
            })
    }

    pub(super) fn remember(&mut self, mut send: OwnSend) -> OwnSend {
        send.actions(self.observation.status() == Status::Approved);
        self.own_sends
            .retain(|entry| entry.reveal_txid != send.reveal_txid);
        self.own_sends.push(send.clone());

        send
    }
}

impl AsmAdminState {
    pub(super) async fn remember(
        &self,
        authority: Authority,
        id: &str,
        send: OwnSend,
    ) -> Result<OwnSend, String> {
        let mut store = self.store.lock().await;
        let database = store.roles.get_mut(&authority).ok_or("Unknown role")?;
        let held = database.held.get_mut(id).ok_or("Bundle not found")?;
        let result = held.remember(send);
        self.wallet.pairs.update(database);

        Ok(result)
    }

    pub async fn rebroadcast(&self) {
        let Ok(_guard) = self.delivery.try_lock() else {
            return;
        };
        let roles = self
            .store
            .lock()
            .await
            .roles
            .keys()
            .copied()
            .collect::<Vec<_>>();

        for authority in roles {
            let _ = self.check_pairs(authority, true).await;
        }
    }

    pub(super) async fn check_pairs(
        &self,
        authority: Authority,
        retry: bool,
    ) -> Result<(), String> {
        let work = {
            let store = self.store.lock().await;
            let Some(database) = store.roles.get(&authority) else {
                return Ok(());
            };

            database
                .held
                .iter()
                .filter(|(_, held)| !held.bundle.sent_reveals().is_empty())
                .map(|(id, held)| {
                    (
                        id.clone(),
                        held.bundle.sent_reveals().clone(),
                        held.own_sends.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };

        if work.is_empty() {
            return Ok(());
        }

        let config = self.config()?;
        let wallet = self
            .wallet
            .current()
            .filter(|wallet| wallet.network() == self.network)
            .ok_or("Connect the Admin Wallet")?;
        let sources = Sources::new(&config);
        let synced = wallet
            .sync()
            .await
            .map_err(|error| error.to_string())
            .and_then(|status| match status.last_error {
                Some(error) => Err(error.message),
                None => Ok(()),
            });
        let mut error = None;

        for (id, reveals, previous) in work {
            let mut found = Vec::new();
            let mut failure = synced.clone().err();

            for reveal in &reveals {
                if failure.is_some() {
                    break;
                }

                let last = previous
                    .iter()
                    .find(|entry| entry.reveal_txid == reveal.compute_txid().to_string());
                let mut send = match find(&wallet, config.electrum_url(), reveal, last).await {
                    Ok(Some(send)) => send,
                    Ok(None) => continue,
                    Err(message) => {
                        failure = Some(message);
                        break;
                    }
                };

                if retry && send.open() {
                    let approved = self
                        .local(authority, |database, read| database.approved(read, &id))
                        .await
                        .is_ok();

                    if send.may_retry(approved)
                        && self
                            .wallet
                            .current()
                            .is_some_and(|active| Arc::ptr_eq(&wallet, &active))
                    {
                        send.deliver(&wallet, &sources, reveal, false).await;
                    }
                }

                found.push(send);
            }

            let mut store = self.store.lock().await;

            if !self
                .wallet
                .current()
                .is_some_and(|active| Arc::ptr_eq(&wallet, &active))
            {
                return Err("The Admin Wallet changed".into());
            }

            let database = store.roles.get_mut(&authority).ok_or("Role changed")?;
            let held = database.held.get_mut(&id).ok_or("Bundle not found")?;
            held.checked = failure.is_none() && held.bundle.sent_reveals() == &reveals;

            // If Electrum did not answer, then disable both actions. Never infer absence.
            if let Some(message) = failure {
                error = Some(message.clone());

                for send in &mut held.own_sends {
                    send.checked_at_unix_seconds = now();
                    send.commit = Delivery::Unknown {
                        reason: message.clone(),
                    };
                    send.reveal = send.commit.clone();
                    send.child = send.commit.clone();
                    send.can_raise = false;
                }
            } else {
                held.own_sends.clear();

                for send in found {
                    held.remember(send);
                }
            }

            self.wallet.pairs.update(database);
        }

        error.map_or(Ok(()), Err)
    }
}

async fn find(
    service: &WalletService,
    url: &str,
    reveal: &Transaction,
    last: Option<&OwnSend>,
) -> Result<Option<OwnSend>, String> {
    let commit_id = reveal.input[0].previous_output.txid;
    let reveal_id = reveal.compute_txid();
    let commit = {
        let wallet = service.wallet.lock().await;
        let graph = wallet.tx_graph();
        let Some(commit) = graph
            .get_tx(commit_id)
            .or_else(|| last.map(|send| send.commit_tx.clone()))
            .filter(|transaction| own_commit(&wallet, transaction))
        else {
            return Ok(None);
        };
        commit
    };

    let Some(output) = commit.output.first() else {
        return Ok(None);
    };
    let history = script_history(url.into(), output.script_pubkey.clone()).await?;
    let mut send = OwnSend::new(commit, reveal, None);
    send.commit = Delivery::from_history(commit_id, &history);
    send.reveal = Delivery::from_history(reveal_id, &history);

    if let Some(output) = reveal.output.get(1) {
        let history = script_history(url.into(), output.script_pubkey.clone()).await?;
        let wallet = service.wallet.lock().await;
        let graph = wallet.tx_graph();
        let children = graph.outspends(OutPoint::new(reveal_id, 1));
        // The graph can retain several replacements. Follow the spend Electrum
        // sees, even if BDK last saw two replacements in the same second.
        let child = history
            .iter()
            .find(|entry| children.contains(&entry.tx_hash))
            .and_then(|entry| graph.get_tx(entry.tx_hash))
            .or_else(|| last.and_then(|send| send.child_tx.clone()))
            .or_else(|| {
                children
                    .iter()
                    .find_map(|id| wallet.get_tx(*id).map(|entry| entry.tx_node.tx))
            });

        if let Some(child) = child {
            let id = child.compute_txid();
            send.child = Delivery::from_history(id, &history);
            send.child_txid = Some(id.to_string());
            send.child_tx = Some(child);
        }
    }

    if let Some(last) = last {
        if send.commit == Delivery::Missing && last.commit.refused() {
            send.commit = last.commit.clone();
        }

        send.save_bundle = last.save_bundle;
        send.package_refused = last.package_refused && send.reveal == Delivery::Missing;
    }

    Ok(Some(send))
}

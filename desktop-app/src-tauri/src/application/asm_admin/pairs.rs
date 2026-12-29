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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<BroadcastFailure>,
    #[serde(skip)]
    pub(super) reveal_tx: Arc<Transaction>,
    #[serde(skip)]
    pub(super) commit_tx: Arc<Transaction>,
    #[serde(skip)]
    pub(super) child_tx: Option<Arc<Transaction>>,
    // If a commit or child was refused, then another source may still hold it.
    // The next successful check builds a new record without these coins.
    #[serde(skip)]
    pub(super) unchecked_inputs: Vec<OutPoint>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastFailure {
    code: &'static str,
    message: String,
    commit_tx_hex: String,
    reveal_tx_hex: String,
    child_tx_hex: String,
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
            // If the node explicitly refuses, then an ambiguous relay error cannot hide it.
            Err(error)
                if error.outcome == TxOutcome::Rejected
                    || error
                        .errors
                        .last()
                        .is_some_and(|source| source.kind == FailureKind::Rejected) =>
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
            failure: None,
            reveal_tx: Arc::new(reveal.clone()),
            commit_tx: commit,
            child_tx: child,
            unchecked_inputs: vec![],
        }
    }

    // If approval lapses or the commit was refused, then no retry is allowed.
    pub(super) fn may_retry(&self, approved: bool) -> bool {
        approved && self.open() && !self.commit.refused()
    }

    fn child_adds_coins(&self) -> bool {
        let parents = [self.commit_tx.compute_txid(), self.reveal_tx.compute_txid()];

        self.child_tx.as_ref().is_some_and(|child| {
            child
                .input
                .iter()
                .any(|input| !parents.contains(&input.previous_output.txid))
        })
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
        raising: bool,
    ) {
        self.broadcast(wallet, sources, raising).await;
        self.unchecked_inputs = [
            self.commit.refused().then_some(&self.commit_tx),
            self.child_tx.as_ref().filter(|_| self.child.refused()),
        ]
        .into_iter()
        .flatten()
        .flat_map(|transaction| &transaction.input)
        .map(|input| input.previous_output)
        .collect();
        // If any part was refused or delivery is uncertain, then return the signed attempt.
        let reason = [&self.commit, &self.reveal, &self.child]
            .into_iter()
            .find_map(|delivery| match delivery {
                Delivery::Refused { reason } | Delivery::Unknown { reason } => Some(reason),
                _ => None,
            });
        self.failure = reason
            .zip(self.child_tx.as_ref())
            .map(|(reason, child)| BroadcastFailure {
                code: "broadcast_failed",
                message: reason.clone(),
                commit_tx_hex: serialize_hex(&self.commit_tx),
                reveal_tx_hex: serialize_hex(&self.reveal_tx),
                child_tx_hex: serialize_hex(child),
            });
    }

    async fn broadcast(&mut self, wallet: &WalletService, sources: &Sources, raising: bool) {
        let reveal = self.reveal_tx.as_ref();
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
    pub(super) fn own_send(&self, reveal: &Transaction) -> Option<&OwnSend> {
        self.own_sends
            .iter()
            .find(|send| send.reveal_tx.as_ref() == reveal)
    }

    pub(super) fn needs_check(&self) -> bool {
        // If approval has ended, then only an unchecked bundle, an open pair with an
        // accepted commit or a refusal with locked coins needs another lookup.
        !self.bundle.sent_reveals().is_empty()
            && (self.observation.status() == Status::Approved
                || self.check_error.is_some()
                || self.own_sends.iter().any(|send| {
                    !send.unchecked_inputs.is_empty()
                        || send.open()
                            && matches!(send.commit, Delivery::Mempool | Delivery::Mined { .. })
                }))
    }

    pub(super) fn can_send(&self, height: u32) -> bool {
        self.observation.status() == Status::Approved
            && self.check_error.is_none()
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

        // If the signer changed during delivery, then discard the previous signer's result.
        // Only the coins of a refusal stay locked until the next check.
        if held.own_send(&send.reveal_tx).is_none() {
            self.wallet.pairs.keep_unchecked(&send);
            return Err("The signer changed".into());
        }

        let result = held.remember(send);
        self.wallet.pairs.update(database);

        Ok(result)
    }

    pub async fn rebroadcast(&self) {
        let Ok(_guard) = self.delivery.try_lock() else {
            return;
        };
        let _ = self.check_pairs(None).await;
    }

    // If this is a preview, then sync and check only the selection. Otherwise
    // share one wallet sync across every role and retry eligible broadcasts.
    pub(super) async fn check_pairs(
        &self,
        selected: Option<(Authority, &str)>,
    ) -> Result<(), String> {
        let (signer, work) = {
            let store = self.store.lock().await;
            let mut work = Vec::new();

            for (&authority, database) in &store.roles {
                for (id, held) in &database.held {
                    if selected.is_some_and(|selection| selection != (authority, id.as_str()))
                        || !held.needs_check()
                    {
                        continue;
                    }

                    work.push((
                        authority,
                        id.clone(),
                        held.bundle.sent_reveals().clone(),
                        held.own_sends.clone(),
                        held.observation.status() == Status::Approved,
                    ));
                }
            }

            (store.signer, work)
        };

        let wallet = self
            .wallet
            .current()
            .filter(|wallet| wallet.network() == self.network);

        if selected.is_none()
            && work.is_empty()
            && wallet
                .as_ref()
                .is_none_or(|wallet| wallet.sync_status().last_error.is_none())
        {
            return Ok(());
        }

        let wallet = wallet.ok_or("Connect the Admin Wallet")?;
        let config = self.config()?;
        let sources = Sources::new(&config);
        let synced = wallet
            .sync()
            .await
            .map_err(|error| error.to_string())
            .and_then(|status| match status.last_error {
                Some(error) => Err(error.message),
                None => Ok(()),
            });
        let mut error = synced.clone().err();

        for (authority, id, reveals, previous, approved) in work {
            let mut found = Vec::new();
            let mut failure = synced.clone().err();

            for reveal in &reveals {
                if failure.is_some() {
                    break;
                }

                let last = previous
                    .iter()
                    .find(|entry| entry.reveal_tx.as_ref() == reveal);

                if let Some(mined) = last
                    .filter(|send| !approved && !send.open() && send.unchecked_inputs.is_empty())
                {
                    found.push(mined.clone());
                    continue;
                }

                let mut send = match find(&wallet, config.electrum_url(), reveal, last).await {
                    Ok(Some(send)) => send,
                    Ok(None) => continue,
                    Err(message) => {
                        failure = Some(message);
                        break;
                    }
                };

                if selected.is_none() && send.open() {
                    let approved = self
                        .local(authority, |database, read| {
                            if Some(read.signer) != signer {
                                return Err("The signer changed".into());
                            }

                            database.approved(read, &id)
                        })
                        .await
                        .is_ok();

                    if send.may_retry(approved)
                        && self
                            .wallet
                            .current()
                            .is_some_and(|active| Arc::ptr_eq(&wallet, &active))
                    {
                        send.deliver(&wallet, &sources, false).await;
                    }
                }

                found.push(send);
            }

            let mut store = self.store.lock().await;

            if store.signer != signer
                || !self
                    .wallet
                    .current()
                    .is_some_and(|active| Arc::ptr_eq(&wallet, &active))
            {
                return Err("The Admin Wallet changed".into());
            }

            let database = store.roles.get_mut(&authority).ok_or("Role changed")?;
            let held = database.held.get_mut(&id).ok_or("Bundle not found")?;

            if held.observation.status() == Status::Approved
                || held.bundle.sent_reveals() == &reveals
            {
                held.check_error = failure.clone();
            }

            // If Electrum did not answer, then disable both actions. Never infer absence.
            if let Some(message) = failure {
                error = Some(message.clone());

                for send in &mut held.own_sends {
                    if !approved && !send.open() {
                        continue;
                    }

                    send.checked_at_unix_seconds = now();
                    send.can_raise = false;

                    // If a broadcast was refused, then an outage cannot undo that refusal.
                    if !send.commit.refused() {
                        send.commit = Delivery::Unknown {
                            reason: message.clone(),
                        };

                        if !send.package_refused {
                            send.reveal = send.commit.clone();

                            if !send.child.refused() {
                                send.child = send.commit.clone();
                            }
                        }
                    }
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
    let reveal_id = reveal.compute_txid();
    let commit = {
        let wallet = service.wallet.lock().await;
        let Some(commit) = own_commit(&wallet, reveal, last.map(|send| &send.commit_tx)) else {
            return Ok(None);
        };
        commit
    };

    let commit_id = commit.compute_txid();
    let history = script_history(url.into(), commit.output[0].script_pubkey.clone()).await?;
    let mut send = OwnSend::new(commit, reveal, None);
    send.commit = Delivery::from_history(commit_id, &history);
    send.reveal = Delivery::from_history(reveal_id, &history);

    // If the commit is gone and another transaction took its coins, then the send is over.
    // A retry could cancel that transaction.
    if send.commit == Delivery::Missing
        && last.is_none_or(|last| !last.commit.refused())
        && service.spent_elsewhere(&*service.wallet.lock().await, &send.commit_tx)
    {
        return Ok(None);
    }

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
            .or_else(|| {
                // If the commit or child was refused, then the child's added coins are free
                // after this check. Forget the child, as a retry could cancel a payment.
                last.filter(|send| {
                    !((send.commit.refused() || send.child.refused()) && send.child_adds_coins())
                })
                .and_then(|send| send.child_tx.clone())
            })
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

        if send.child == Delivery::Missing
            && last.child.refused()
            && send.child_txid == last.child_txid
        {
            send.child = last.child.clone();
        }

        if send.reveal == Delivery::Missing && last.reveal.refused() {
            send.reveal = last.reveal.clone();
        }

        if send.commit.refused() || send.reveal.refused() || send.child.refused() {
            send.failure = last.failure.clone();
        }
    }

    Ok(Some(send))
}

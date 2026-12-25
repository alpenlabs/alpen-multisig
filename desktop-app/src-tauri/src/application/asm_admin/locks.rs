//! Wallet sessions come and go. The loaded bundles determine which coins are locked.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
};

use asm_admin_core::status::Status;
use bdk_wallet::Wallet;
use bitcoin::{OutPoint, Transaction, Txid};

use super::{Delivery, LocalDatabase};

#[derive(Clone, Default)]
pub(crate) struct PairLocks(Arc<RwLock<HashMap<Txid, PairLock>>>);

struct PairLock {
    commit: Txid,
    approved: bool,
    refused: bool,
    child: Option<Txid>,
    inputs: Vec<OutPoint>,
    added: Vec<OutPoint>,
}

pub(super) fn own_commit(wallet: &Wallet, commit: &Transaction) -> bool {
    wallet.sent_and_received(commit).0 != bitcoin::Amount::ZERO
}

impl PairLocks {
    pub(super) fn update(&self, database: &LocalDatabase) {
        let mut locks = self.0.write().unwrap_or_else(|error| error.into_inner());

        for held in database.held.values() {
            for reveal in held.bundle.sent_reveals() {
                let id = reveal.compute_txid();
                let own = held
                    .own_sends
                    .iter()
                    .find(|send| send.reveal_txid == id.to_string());
                let lock = locks.entry(id).or_insert_with(|| PairLock {
                    commit: reveal.input[0].previous_output.txid,
                    approved: false,
                    refused: false,
                    child: None,
                    inputs: vec![],
                    added: vec![],
                });
                lock.approved = held.observation.status() == Status::Approved;

                if let Some(send) = own {
                    lock.refused = send.commit.refused();
                    lock.child = send.child_tx.as_deref().map(Transaction::compute_txid);
                    // If the old child is gone, then a new child can select its
                    // confirmed fee coins again. Uncertain delivery keeps them locked.
                    lock.added = send
                        .child_tx
                        .iter()
                        .filter(|_| {
                            matches!(send.child, Delivery::Mempool | Delivery::Unknown { .. })
                        })
                        .flat_map(|child| child.input.iter())
                        .map(|input| input.previous_output)
                        .filter(|coin| coin.txid != id && coin.txid != lock.commit)
                        .collect();
                    lock.inputs = send
                        .commit_tx
                        .input
                        .iter()
                        .map(|input| input.previous_output)
                        .collect();
                }
            }
        }
    }

    pub(crate) fn contains(&self, transaction: &Transaction) -> bool {
        let locks = self.0.read().unwrap_or_else(|error| error.into_inner());
        let id = transaction.compute_txid();

        locks.contains_key(&id)
            || locks
                .values()
                .any(|pair| pair.commit == id || pair.child == Some(id))
            || transaction.input.iter().any(|input| {
                input.previous_output.vout == 1 && locks.contains_key(&input.previous_output.txid)
            })
    }

    pub(crate) fn reserve(&self, wallet: &Wallet, reserved: &mut HashSet<OutPoint>) {
        let locks = self.0.read().unwrap_or_else(|error| error.into_inner());

        for (&reveal, pair) in locks.iter() {
            if wallet
                .get_tx(reveal)
                .is_some_and(|entry| entry.chain_position.is_confirmed())
            {
                continue;
            }

            // If a commit is evicted, then keep its inputs locked until refusal.
            if pair.approved && !pair.refused {
                reserved.extend(&pair.inputs);
                reserved.extend(&pair.added);
            }

            let Some(commit) = wallet
                .tx_graph()
                .get_tx(pair.commit)
                .filter(|transaction| own_commit(wallet, transaction))
            else {
                continue;
            };
            let coin = OutPoint::new(reveal, 1);
            let children = wallet.tx_graph().outspends(coin);
            let waiting = children.iter().any(|id| wallet.get_tx(*id).is_some());

            if pair.approved && !pair.refused {
                reserved.extend(commit.input.iter().map(|input| input.previous_output));
            }

            if pair.approved || waiting {
                reserved.insert(OutPoint::new(pair.commit, 1));
            }

            reserved.insert(coin);

            for child in children.iter().copied().chain(pair.child) {
                reserved.insert(OutPoint::new(child, 0));
            }
        }
    }
}

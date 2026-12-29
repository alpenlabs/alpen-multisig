//! Wallet sessions come and go. The loaded bundles determine which coins are locked.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
};

use asm_admin_core::status::Status;
use bdk_wallet::Wallet;
use bitcoin::{
    secp256k1::{schnorr::Signature, XOnlyPublicKey, SECP256K1},
    taproot::{ControlBlock, LeafVersion},
    Amount, OutPoint, Script, Transaction, Txid,
};
use strata_l1_envelope_fmt::parse_signed_envelope_leaf;

use crate::infrastructure::broadcast_tx::Reveal;

use super::{LocalDatabase, OwnSend};

#[derive(Clone, Default)]
pub(crate) struct PairLocks(Arc<RwLock<HashMap<Transaction, PairLock>>>);

struct PairLock {
    commit: Txid,
    approved: bool,
    refused: bool,
    child: Option<Txid>,
    known: Option<Arc<Transaction>>,
    added: Vec<OutPoint>,
    unchecked: Vec<OutPoint>,
}

// If a stored reveal identifies our commit, then it spends output zero with
// the committed inscription script and a valid signature. A TXID omits the witness.
pub(super) fn own_commit(
    wallet: &Wallet,
    reveal: &Transaction,
    known: Option<&Arc<Transaction>>,
) -> Option<Arc<Transaction>> {
    let [input] = reveal.input.as_slice() else {
        return None;
    };
    let coin = input.previous_output;

    if coin.vout != 0 || !input.script_sig.is_empty() || input.witness.len() != 3 {
        return None;
    }

    let commit = wallet.tx_graph().get_tx(coin.txid).or_else(|| {
        known
            .filter(|transaction| transaction.compute_txid() == coin.txid)
            .cloned()
    })?;
    let output = commit.output.first()?;

    if !output.script_pubkey.is_p2tr() || wallet.sent_and_received(&commit).0 == Amount::ZERO {
        return None;
    }

    let destination = XOnlyPublicKey::from_slice(&output.script_pubkey.as_bytes()[2..]).ok()?;
    let script = Script::from_bytes(&input.witness[1]);
    let control = ControlBlock::decode(&input.witness[2]).ok()?;

    if control.leaf_version != LeafVersion::TapScript
        || !control.verify_taproot_commitment(SECP256K1, destination, script)
    {
        return None;
    }

    let leaf = parse_signed_envelope_leaf(script).ok()?;
    let key = XOnlyPublicKey::from_slice(leaf.pubkey()).ok()?;
    let signature = Signature::from_slice(&input.witness[0]).ok()?;
    let message = Reveal::message(reveal, output, script).ok()?;
    SECP256K1.verify_schnorr(&signature, &message, &key).ok()?;

    Some(commit)
}

impl PairLocks {
    pub(super) fn update(&self, database: &LocalDatabase) {
        let mut locks = self.0.write().unwrap_or_else(|error| error.into_inner());

        for held in database.held.values() {
            for reveal in held.bundle.sent_reveals() {
                let id = reveal.compute_txid();
                let own = held.own_send(reveal);
                let lock = locks.entry(reveal.clone()).or_insert_with(|| PairLock {
                    commit: reveal.input[0].previous_output.txid,
                    approved: false,
                    refused: false,
                    child: None,
                    known: None,
                    added: vec![],
                    unchecked: vec![],
                });
                lock.approved = held.observation.status() == Status::Approved;

                if let Some(send) = own {
                    lock.refused = send.commit.refused();
                    lock.child = send.child_tx.as_deref().map(Transaction::compute_txid);
                    // If Electrum misses a known child, then its added coins still
                    // belong to the replacement until the child is refused.
                    lock.added = send
                        .child_tx
                        .iter()
                        .filter(|_| !send.child.refused())
                        .flat_map(|child| child.input.iter())
                        .map(|input| input.previous_output)
                        .filter(|coin| coin.txid != id && coin.txid != lock.commit)
                        .collect();
                    lock.unchecked = send.unchecked_inputs.clone();
                    lock.known = Some(send.commit_tx.clone());
                } else if held.check_error.is_none() {
                    // A successful check found no send of this wallet, so its coins are free.
                    lock.refused = true;
                    lock.unchecked.clear();
                }
            }
        }
    }

    pub(super) fn keep_unchecked(&self, send: &OwnSend) {
        let mut locks = self.0.write().unwrap_or_else(|error| error.into_inner());

        if let Some(lock) = locks.get_mut(send.reveal_tx.as_ref()) {
            lock.unchecked = send.unchecked_inputs.clone();
        }
    }

    pub(crate) fn contains(&self, wallet: &Wallet, transaction: &Transaction) -> bool {
        let locks = self.0.read().unwrap_or_else(|error| error.into_inner());
        let id = transaction.compute_txid();

        locks.iter().any(|(reveal, pair)| {
            let reveal_id = reveal.compute_txid();
            let matches = pair.commit == id
                || reveal_id == id
                || pair.child == Some(id)
                || transaction
                    .input
                    .iter()
                    .any(|input| input.previous_output == OutPoint::new(reveal_id, 1));

            matches && own_commit(wallet, reveal, pair.known.as_ref()).is_some()
        })
    }

    pub(crate) fn reserve(&self, wallet: &Wallet, reserved: &mut HashSet<OutPoint>) {
        let locks = self.0.read().unwrap_or_else(|error| error.into_inner());

        for (transaction, pair) in locks.iter() {
            let reveal = transaction.compute_txid();

            // If a commit or child was refused, then keep its inputs locked until a successful
            // check no longer finds it, even if approval lapses or the reveal is mined.
            reserved.extend(&pair.unchecked);

            if wallet
                .get_tx(reveal)
                .is_some_and(|entry| entry.chain_position.is_confirmed())
            {
                continue;
            }

            let Some(commit) = own_commit(wallet, transaction, pair.known.as_ref()) else {
                continue;
            };
            let coin = OutPoint::new(reveal, 1);
            let children = wallet.tx_graph().outspends(coin);
            let waiting = children.iter().any(|id| wallet.get_tx(*id).is_some());

            // If a commit is evicted, then keep its inputs locked until refusal.
            if pair.approved && !pair.refused {
                reserved.extend(&pair.added);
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

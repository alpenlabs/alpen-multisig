//! Ending bundles, the move to Past, and the confirmation checks each pass needs.
//!
//! The app and the coordinator call the same functions here, each with its own clock and its own
//! Electrum server. A deletion on one party never forces another party to delete its copy.
//!
//! Invariants checked at run time here:
//!
//! - If a bundle is deleted, then it ended ([`crate::bundle::bundle_ended`]) and the party allows
//!   it, and exactly its transactions with [`FINAL_CONFIRMATIONS`] move to Past, with the facts
//!   that the same refresh read.
//! - If a transaction is in a party's Past list, then the party never asks Electrum about its
//!   status again ([`confirmation_checks`]).

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use bitcoin::{OutPoint, ScriptBuf, Txid};
use serde::{Deserialize, Serialize};

use crate::bundle::{BundleId, BundleStatus, FINAL_CONFIRMATIONS};
use crate::wire::unix_seconds;

/// What a party's Electrum server says about one transaction at one refresh.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChainFacts {
    /// Confirmations of the transaction itself; 0 while it is not in a block.
    pub confirmations: u64,
    /// The most confirmations of another transaction that spends one of its inputs.
    pub conflict_confirmations: u64,
    /// Time of the block that holds the transaction, if it is in one and Electrum says.
    pub block_time: Option<SystemTime>,
}

/// One transaction whose chain facts a refresh needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainCheck {
    pub txid: Txid,
    /// The spent outputs and their scripts, to look for a conflicting spend.
    pub inputs: Vec<(OutPoint, ScriptBuf)>,
}

/// One entry of a Past list: a block payouts transaction with [`FINAL_CONFIRMATIONS`] whose
/// bundle was deleted. Kept forever and never checked again by the party that moved it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PastTransaction {
    pub txid: Txid,
    /// Time of the block that holds the transaction, if Electrum said.
    #[serde(with = "unix_seconds::optional", rename = "blockTimeUnixSeconds")]
    pub block_time: Option<SystemTime>,
}

impl PastTransaction {
    /// If a transaction is in a Past list, then it stays there and counts as final for every
    /// bundle that holds it. Preserve the block time the party recorded.
    pub fn final_facts(&self) -> ChainFacts {
        ChainFacts {
            confirmations: FINAL_CONFIRMATIONS,
            conflict_confirmations: 0,
            block_time: self.block_time,
        }
    }
}

/// If a transaction is in a party's Past list, then the party never asks Electrum about it
/// again. Check every other transaction once per pass, even if several bundles hold it.
pub fn confirmation_checks(
    checks: impl Iterator<Item = ChainCheck>,
    in_past: impl Fn(&Txid) -> bool,
) -> Vec<ChainCheck> {
    let mut seen = BTreeSet::new();

    checks
        .filter(|check| !in_past(&check.txid) && seen.insert(check.txid))
        .collect()
}

/// What one refresh deletes, by the deletion rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ending {
    /// Bundles to delete.
    pub deleted: BTreeSet<BundleId>,
    /// Transactions that move to Past, ascending by transaction ID.
    pub past: Vec<PastTransaction>,
}

/// Applies the deletion rule to every held bundle at one refresh.
///
/// `held` lists the transactions of every bundle the party holds. `statuses` has the status of
/// each bundle that this refresh classified ([`crate::bundle::Bundle::classify`]); a bundle
/// without one stays. A bundle is deleted if its status says it ended and `may_delete` allows it.
/// Its transactions with [`FINAL_CONFIRMATIONS`] move to Past, with the block time from `facts`
/// (the same refresh; no new lookup), unless a bundle that stays holds them: that bundle moves
/// them when it ends. The other transactions of a deleted bundle are dropped.
pub fn end_bundles(
    held: &BTreeMap<BundleId, BTreeSet<Txid>>,
    statuses: &BTreeMap<BundleId, BundleStatus>,
    facts: &BTreeMap<Txid, ChainFacts>,
    may_delete: impl Fn(&BundleId) -> bool,
) -> Ending {
    let deleted: BTreeSet<BundleId> = statuses
        .iter()
        .filter(|(bundle_id, status)| {
            status.ended && held.contains_key(bundle_id) && may_delete(bundle_id)
        })
        .map(|(bundle_id, _)| *bundle_id)
        .collect();
    let staying: BTreeSet<Txid> = held
        .iter()
        .filter(|(bundle_id, _)| !deleted.contains(bundle_id))
        .flat_map(|(_, txids)| txids.iter().copied())
        .collect();
    let past: BTreeSet<Txid> = deleted
        .iter()
        .filter_map(|bundle_id| statuses.get(bundle_id))
        .flat_map(|status| status.final_past.iter().copied())
        .filter(|txid| !staying.contains(txid))
        .collect();

    Ending {
        deleted,
        past: past
            .into_iter()
            .map(|txid| PastTransaction {
                txid,
                block_time: facts.get(&txid).and_then(|chain| chain.block_time),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use bitcoin::hashes::Hash;

    use super::*;
    use crate::bundle::{bundle_ended, place, PsbtFacts, PsbtPlace};

    const BLOCK_TIME: u64 = 1_765_000_000;

    fn txid(byte: u8) -> Txid {
        Txid::from_byte_array([byte; 32])
    }

    fn psbt_facts(confirmations: u64, conflict_confirmations: u64) -> PsbtFacts {
        PsbtFacts {
            confirmations,
            conflict_confirmations,
            fully_signed: true,
        }
    }

    #[test]
    fn the_deletion_rule() {
        let final_past = psbt_facts(FINAL_CONFIRMATIONS, 0);
        let final_conflict = psbt_facts(0, FINAL_CONFIRMATIONS);
        let confirming = psbt_facts(1, 0);
        let almost_final = psbt_facts(FINAL_CONFIRMATIONS - 1, 0);
        let unconfirmed = psbt_facts(0, 0);
        let conflict_confirming = psbt_facts(0, 1);

        // Every PSBT final: ended, expired or not.
        for expired in [false, true] {
            assert!(bundle_ended(expired, [final_past, final_conflict]));
        }

        // Not expired: ended only once every PSBT is final.
        for other in [confirming, almost_final, unconfirmed, conflict_confirming] {
            assert!(!bundle_ended(false, [final_past, other]));
        }

        // Expired: ended unless a PSBT has 1 to 5 confirmations.
        assert!(bundle_ended(true, [unconfirmed]));
        assert!(bundle_ended(
            true,
            [final_past, unconfirmed, conflict_confirming]
        ));
        assert!(!bundle_ended(true, [confirming, unconfirmed]));
        assert!(!bundle_ended(true, [almost_final, final_past]));
        // Meanwhile the unconfirmed PSBT is expired and leaves the screens; the confirming one
        // shows in Past.
        assert_eq!(place(unconfirmed, true), PsbtPlace::Expired);
        assert_eq!(place(almost_final, true), PsbtPlace::Past);
    }

    fn status(ended: bool, final_past: &[Txid]) -> BundleStatus {
        BundleStatus {
            ended,
            places: BTreeMap::new(),
            final_past: final_past.iter().copied().collect(),
        }
    }

    #[test]
    fn a_deleted_bundle_moves_its_final_transactions_to_past() {
        let ended = BundleId::from_txids([txid(1), txid(2)]);
        let running = BundleId::from_txids([txid(3)]);
        let unclassified = BundleId::from_txids([txid(4)]);
        let held: BTreeMap<_, _> = [
            (ended, [txid(1), txid(2)].into()),
            (running, [txid(3)].into()),
            (unclassified, [txid(4)].into()),
        ]
        .into();
        let statuses: BTreeMap<_, _> = [
            (ended, status(true, &[txid(1)])),
            (running, status(false, &[txid(3)])),
        ]
        .into();
        let block_time = UNIX_EPOCH + Duration::from_secs(BLOCK_TIME);
        let facts: BTreeMap<_, _> = [(
            txid(1),
            ChainFacts {
                confirmations: FINAL_CONFIRMATIONS,
                conflict_confirmations: 0,
                block_time: Some(block_time),
            },
        )]
        .into();

        let ending = end_bundles(&held, &statuses, &facts, |_| true);
        assert_eq!(ending.deleted, [ended].into());
        assert_eq!(
            ending.past,
            vec![PastTransaction {
                txid: txid(1),
                block_time: Some(block_time),
            }]
        );

        // A party that may not delete the bundle keeps it, and Past gains nothing.
        assert_eq!(
            end_bundles(&held, &statuses, &facts, |bundle_id| *bundle_id != ended),
            Ending::default()
        );
    }

    #[test]
    fn a_transaction_that_a_staying_bundle_holds_does_not_move_to_past() {
        let small = BundleId::from_txids([txid(1)]);
        let large = BundleId::from_txids([txid(1), txid(2)]);
        let held: BTreeMap<_, _> = [
            (small, [txid(1)].into()),
            (large, [txid(1), txid(2)].into()),
        ]
        .into();
        let statuses: BTreeMap<_, _> = [
            (small, status(true, &[txid(1)])),
            (large, status(false, &[txid(1)])),
        ]
        .into();

        let ending = end_bundles(&held, &statuses, &BTreeMap::new(), |_| true);
        assert_eq!(ending.deleted, [small].into());
        assert!(ending.past.is_empty());
    }

    #[test]
    fn confirmation_checks_skip_past_and_check_shared_transactions_once() {
        let checks = [1, 2, 3, 2].map(|byte| ChainCheck {
            txid: txid(byte),
            inputs: Vec::new(),
        });
        let needed = confirmation_checks(checks.into_iter(), |id| *id == txid(1));

        assert_eq!(
            needed.iter().map(|check| check.txid).collect::<Vec<_>>(),
            [txid(2), txid(3)]
        );
    }

    #[test]
    fn a_past_entry_is_a_transaction_id_and_a_block_time() {
        let entry = PastTransaction {
            txid: txid(1),
            block_time: Some(UNIX_EPOCH + Duration::from_secs(BLOCK_TIME)),
        };
        let value = serde_json::to_value(entry).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"txid": txid(1).to_string(), "blockTimeUnixSeconds": BLOCK_TIME})
        );
        assert_eq!(
            serde_json::from_value::<PastTransaction>(value).unwrap(),
            entry
        );
    }
}

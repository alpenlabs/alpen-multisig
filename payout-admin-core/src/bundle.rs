//! Bundles of block payouts transactions.
//!
//! One "Block payouts" dialog creates one bundle: the PSBTs of the block payouts transactions that
//! the dialog built. Admins, the app's local database and the coordinator exchange bundles as a
//! whole, as one JSON file ([`BundleFile`]):
//!
//! ```json
//! {
//!   "type": "strata-block-payouts-bundle",
//!   "version": 1,
//!   "network": "regtest",
//!   "createdAtUnixSeconds": 1765000000,
//!   "psbts": ["cHNidP8B…", "cHNidP8B…"]
//! }
//! ```
//!
//! The file holds no false-claim report, no "verified" mark and no list of transaction IDs.
//!
//! A new [`Bundle`] is checked by [`check_incoming`] or [`Bundle::create`]; it has no
//! `Deserialize`. The app and the coordinator take bundles in through the same checks:
//!
//! - the type, version and network match;
//! - every PSBT passes [`block_payouts_tx::import_psbt`] (unfinalized, shape, normalized);
//! - the change output of every PSBT pays an Admin Wallet change address of a signer
//!   ([`block_payouts_tx::check_change_output`]);
//! - the amount and script of every input equal the spent output that Bitcoin reports
//!   ([`check_inputs`], through the caller's [`OutputLookup`]);
//! - a copy of a bundle that the receiver already holds is merged into it ([`Bundle::merge`]).
//!
//! Invariants checked at run time here:
//!
//! - If a PSBT is in a bundle, then its unsigned transaction and the spent outputs it carries never
//!   change: merging refuses a copy that differs in either. Only signatures are added.
//! - If a PSBT is accepted into a bundle, then the amount and script of every input equal the spent
//!   output on Bitcoin.
//! - If two copies of a bundle are merged, then the result has the union of their signatures and
//!   the later creation timestamp, where a timestamp in the future counts as the receiver's now.
//!
//! Pending or Past is computed from chain facts on every refresh ([`PsbtFacts`], [`place`],
//! [`Bundle::classify`]); it is never stored in a bundle.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;
use std::time::{Duration, SystemTime};

use bitcoin::{
    hashes::{sha256, Hash, HashEngine},
    psbt::Psbt,
    Network, OutPoint, TxOut, Txid,
};
use serde::{Deserialize, Serialize};

use crate::block_payouts_tx::{self, Analysis, BlockPayoutsTxError, PasteOutcome};
use crate::deployment::Deployment;
use crate::past::ChainCheck;
use crate::wire::unix_seconds;

pub const BUNDLE_TYPE: &str = "strata-block-payouts-bundle";
pub const BUNDLE_VERSION: u32 = 1;
/// A bundle expires this long after its creation timestamp.
pub const BUNDLE_LIFETIME: Duration = Duration::from_secs(4 * 24 * 60 * 60);
/// A transaction or conflicting spend at this depth counts as final for bundle deletion.
/// The false-claim report check uses the same depth.
pub const FINAL_CONFIRMATIONS: u64 = crate::report::ACK_MIN_CONFIRMATIONS;

// ── File format ──────────────────────────────────────────────────────────────

/// A bundle as it travels: in an exported file, in an upload to the coordinator and in the
/// coordinator's list. Nothing in it is trusted; [`check_incoming`] turns it into a [`Bundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleFile {
    /// Always [`BUNDLE_TYPE`].
    #[serde(rename = "type")]
    pub bundle_type: String,
    /// Always [`BUNDLE_VERSION`].
    pub version: u32,
    pub network: Network,
    /// Creation time of the whole bundle, in epoch seconds. Not part of the bundle ID.
    #[serde(with = "unix_seconds", rename = "createdAtUnixSeconds")]
    pub created_at: SystemTime,
    /// Every PSBT of the bundle as base64, with the signatures collected so far.
    pub psbts: Vec<String>,
}

impl BundleFile {
    /// Reads a bundle file. Checks only that it is JSON of the right shape; [`check_incoming`]
    /// does the rest.
    pub fn from_json(text: &str) -> Result<Self, BundleError> {
        serde_json::from_str(text).map_err(|error| BundleError::NotJson(error.to_string()))
    }

    /// The file as pretty-printed JSON, for export.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a bundle file serializes")
    }

    /// The transaction IDs of the PSBTs that decode. A PSBT that does not decode is skipped;
    /// [`check_incoming`] reports it.
    pub fn txids(&self) -> BTreeSet<Txid> {
        self.psbts
            .iter()
            .filter_map(|text| text.trim().parse::<Psbt>().ok())
            .map(|psbt| psbt.unsigned_tx.compute_txid())
            .collect()
    }

    /// Every outpoint that the PSBTs spend, for a caller that fetches the spent outputs before it
    /// calls [`check_incoming`] (for example into a `HashMap<OutPoint, TxOut>`). A PSBT that does
    /// not decode is skipped; [`check_incoming`] reports it.
    pub fn input_outpoints(&self) -> BTreeSet<OutPoint> {
        self.psbts
            .iter()
            .filter_map(|text| text.trim().parse::<Psbt>().ok())
            .flat_map(|psbt| {
                psbt.unsigned_tx
                    .input
                    .into_iter()
                    .map(|input| input.previous_output)
            })
            .collect()
    }
}

// ── Errors ───────────────────────────────────────────────────────────────────

/// Why a bundle, a copy of a bundle or a PSBT for a bundle was not accepted.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BundleError {
    #[error("the bundle file is not valid: {0}")]
    NotJson(String),
    #[error("not a block payouts bundle: the type must be \"{BUNDLE_TYPE}\"")]
    WrongType,
    #[error("bundle version {0} is not supported; this app reads version {BUNDLE_VERSION}")]
    WrongVersion(u32),
    #[error("the bundle is for {found}, this app is on {expected}")]
    WrongNetwork { expected: Network, found: Network },
    #[error("the creation timestamp is out of range")]
    BadTimestamp,
    #[error("the bundle has no transactions")]
    Empty,
    #[error("transaction {position} of the bundle: {error}")]
    Psbt {
        /// 0-based position in the file.
        position: usize,
        error: BlockPayoutsTxError,
    },
    #[error("transaction {txid}: {error}")]
    Transaction {
        txid: Txid,
        error: BlockPayoutsTxError,
    },
    #[error("transaction {0} is in the bundle twice")]
    DuplicateTransaction(Txid),
    /// The caller's Electrum server could not be asked. Retry later; the bundle may be valid.
    #[error("cannot check the inputs against Bitcoin: {0}")]
    ChainUnavailable(String),
    /// The Electrum server does not know a spent output. Retry later; the bundle may be valid.
    #[error("transaction {txid}: Bitcoin does not know input {outpoint}")]
    UnknownInput { txid: Txid, outpoint: OutPoint },
    #[error("transaction {txid}: the amount or script of input {outpoint} differs from Bitcoin")]
    InputMismatch { txid: Txid, outpoint: OutPoint },
    #[error("transaction {0} changed: only signatures may be added to a transaction")]
    TransactionChanged(Txid),
    #[error("transaction {0} is not in this bundle")]
    UnknownTransaction(Txid),
    #[error("bundles {0} and {1} are different bundles")]
    DifferentBundles(BundleId, BundleId),
}

// ── Bundle ID ────────────────────────────────────────────────────────────────

/// Names a bundle: SHA-256 over the transaction IDs of all its PSBTs, sorted ascending by
/// [`Txid`]'s `Ord` (its internal byte order) and concatenated as 32 bytes each in that internal
/// byte order.
///
/// SHA-256 because the `bitcoin` crate already brings it, it is collision resistant (two bundles
/// with different transactions never share an ID) and nothing signs or commits to the ID, so a
/// double hash or a tagged hash adds nothing. The transaction ID does not change when signatures
/// are added, so the bundle ID does not either. It is recomputed from the PSBTs on every import
/// and never read from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BundleId(sha256::Hash);

impl BundleId {
    /// The ID of the bundle that holds exactly these transactions. Order and repetitions do not
    /// matter.
    pub fn from_txids(txids: impl IntoIterator<Item = Txid>) -> Self {
        let sorted: BTreeSet<Txid> = txids.into_iter().collect();
        let mut engine = sha256::Hash::engine();
        for txid in sorted {
            engine.input(txid.as_byte_array());
        }

        Self(sha256::Hash::from_engine(engine))
    }
}

impl std::fmt::Display for BundleId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::str::FromStr for BundleId {
    type Err = bitcoin::hashes::hex::HexToArrayError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self(sha256::Hash::from_str(text)?))
    }
}

// ── Input check ──────────────────────────────────────────────────────────────

/// Read access to Bitcoin through the caller's Electrum server. The app and the coordinator each
/// implement it on their own Electrum access; a prefetched `HashMap<OutPoint, TxOut>` or
/// `BTreeMap<OutPoint, TxOut>` implements it too (see [`BundleFile::input_outpoints`]).
pub trait OutputLookup {
    type Error: std::fmt::Display;

    /// The output that `outpoint` names, from a confirmed or an unconfirmed transaction.
    /// `Ok(None)` when the server knows no such transaction or the transaction has no such output.
    /// `Err` when the server could not be asked.
    fn output(&mut self, outpoint: OutPoint) -> Result<Option<TxOut>, Self::Error>;
}

impl OutputLookup for HashMap<OutPoint, TxOut> {
    type Error = Infallible;

    fn output(&mut self, outpoint: OutPoint) -> Result<Option<TxOut>, Self::Error> {
        Ok(self.get(&outpoint).cloned())
    }
}

impl OutputLookup for BTreeMap<OutPoint, TxOut> {
    type Error = Infallible;

    fn output(&mut self, outpoint: OutPoint) -> Result<Option<TxOut>, Self::Error> {
        Ok(self.get(&outpoint).cloned())
    }
}

/// Checks that the amount and script of every input that the PSBT carries (`witness_utxo`, and
/// `non_witness_utxo` when present) equal the spent output that Bitcoin reports. The signatures
/// commit to them, and the transaction ID does not.
pub fn check_inputs(psbt: &Psbt, chain: &mut impl OutputLookup) -> Result<(), BundleError> {
    let txid = psbt.unsigned_tx.compute_txid();

    if psbt.inputs.len() != psbt.unsigned_tx.input.len() {
        return Err(BundleError::TransactionChanged(txid));
    }

    for (transaction_input, input) in psbt.unsigned_tx.input.iter().zip(&psbt.inputs) {
        let outpoint = transaction_input.previous_output;
        let on_chain = chain
            .output(outpoint)
            .map_err(|error| BundleError::ChainUnavailable(error.to_string()))?
            .ok_or(BundleError::UnknownInput { txid, outpoint })?;

        if input.witness_utxo.as_ref() != Some(&on_chain) {
            return Err(BundleError::InputMismatch { txid, outpoint });
        }

        if let Some(parent) = &input.non_witness_utxo {
            let matches = parent.compute_txid() == outpoint.txid
                && usize::try_from(outpoint.vout)
                    .ok()
                    .and_then(|vout| parent.output.get(vout))
                    == Some(&on_chain);

            if !matches {
                return Err(BundleError::InputMismatch { txid, outpoint });
            }
        }
    }

    Ok(())
}

/// Whether two PSBTs ask for the same signatures: the same unsigned transaction and the same
/// spent outputs.
fn same_transaction(left: &Psbt, right: &Psbt) -> bool {
    let spent_outputs = |psbt: &Psbt| -> Vec<Option<TxOut>> {
        psbt.inputs
            .iter()
            .map(|input| input.witness_utxo.clone())
            .collect()
    };

    left.unsigned_tx == right.unsigned_tx && spent_outputs(left) == spent_outputs(right)
}

// ── Bundle ───────────────────────────────────────────────────────────────────

/// A checked bundle: every PSBT passed the shape checks and the input check, and the ID is
/// computed from the PSBTs. The one exception is the result of [`StoredBundle::merge`].
#[derive(Debug, Clone, PartialEq)]
pub struct Bundle {
    id: BundleId,
    network: Network,
    created_at: SystemTime,
    /// One PSBT per transaction ID; never empty.
    psbts: BTreeMap<Txid, Psbt>,
}

/// Cuts a time to whole epoch seconds, as the file stores it.
fn whole_seconds(time: SystemTime) -> Result<SystemTime, BundleError> {
    let seconds = unix_seconds::seconds(time).map_err(|_| BundleError::BadTimestamp)?;

    unix_seconds::moment(seconds).map_err(|_| BundleError::BadTimestamp)
}

impl Bundle {
    /// Builds the bundle of one "Block payouts" dialog from the PSBTs it created. Runs the same
    /// checks as [`check_incoming`].
    pub fn create(
        deployment: &Deployment,
        created_at: SystemTime,
        psbts: Vec<Psbt>,
        chain: &mut impl OutputLookup,
    ) -> Result<Self, BundleError> {
        let texts = psbts.iter().map(ToString::to_string).collect();

        Self::checked(deployment, whole_seconds(created_at)?, texts, chain)
    }

    fn checked(
        deployment: &Deployment,
        created_at: SystemTime,
        texts: Vec<String>,
        chain: &mut impl OutputLookup,
    ) -> Result<Self, BundleError> {
        if texts.is_empty() {
            return Err(BundleError::Empty);
        }

        let mut psbts = BTreeMap::new();
        for (position, text) in texts.iter().enumerate() {
            let psbt = block_payouts_tx::import_psbt(deployment, text)
                .map_err(|error| BundleError::Psbt { position, error })?;
            // Invariant: a PSBT enters a bundle only if its change pays an Admin Wallet change
            // address of a signer in signers.toml.
            block_payouts_tx::check_change_output(deployment, &psbt)
                .map_err(|error| BundleError::Psbt { position, error })?;
            let txid = psbt.unsigned_tx.compute_txid();

            if psbts.contains_key(&txid) {
                return Err(BundleError::DuplicateTransaction(txid));
            }

            check_inputs(&psbt, chain)?;
            psbts.insert(txid, psbt);
        }

        Ok(Self {
            id: BundleId::from_txids(psbts.keys().copied()),
            network: deployment.network(),
            created_at,
            psbts,
        })
    }

    pub fn id(&self) -> BundleId {
        self.id
    }

    pub fn network(&self) -> Network {
        self.network
    }

    /// The creation timestamp that counts for expiry: never later than the receiver's clock was
    /// when the copy arrived.
    pub fn created_at(&self) -> SystemTime {
        self.created_at
    }

    /// When the bundle expires. `None` only if that time is beyond what `SystemTime` holds.
    pub fn expires_at(&self) -> Option<SystemTime> {
        self.created_at.checked_add(BUNDLE_LIFETIME)
    }

    /// Whether the bundle has expired at `now`: [`BUNDLE_LIFETIME`] or more after its creation
    /// timestamp.
    pub fn is_expired(&self, now: SystemTime) -> bool {
        now.duration_since(self.created_at)
            .is_ok_and(|age| BUNDLE_LIFETIME <= age)
    }

    /// Transaction IDs of all PSBTs, ascending.
    pub fn txids(&self) -> impl Iterator<Item = Txid> + '_ {
        self.psbts.keys().copied()
    }

    /// All PSBTs, by transaction ID.
    pub fn psbts(&self) -> &BTreeMap<Txid, Psbt> {
        &self.psbts
    }

    pub fn psbt(&self, txid: &Txid) -> Option<&Psbt> {
        self.psbts.get(txid)
    }

    /// The bundle as a file, for export and for upload to the coordinator.
    pub fn to_file(&self) -> BundleFile {
        BundleFile {
            bundle_type: BUNDLE_TYPE.into(),
            version: BUNDLE_VERSION,
            network: self.network,
            created_at: self.created_at,
            psbts: self.psbts.values().map(ToString::to_string).collect(),
        }
    }

    /// Merges another copy of the same bundle into this one: the union of the signatures of each
    /// PSBT, and the later creation timestamp, where `other`'s timestamp counts as at most `now`.
    /// Returns how many signatures were added. Refuses, and changes nothing, if `other` is
    /// another bundle or any of its PSBTs differs in its unsigned transaction or spent outputs.
    pub fn merge(
        &mut self,
        deployment: &Deployment,
        other: &Bundle,
        now: SystemTime,
    ) -> Result<usize, BundleError> {
        if self.id != other.id {
            return Err(BundleError::DifferentBundles(self.id, other.id));
        }

        // Invariant: the unsigned transaction of a PSBT never changes; only signatures are added.
        for (txid, theirs) in &other.psbts {
            let ours = self
                .psbts
                .get(txid)
                .ok_or(BundleError::UnknownTransaction(*txid))?;

            if !same_transaction(ours, theirs) {
                return Err(BundleError::TransactionChanged(*txid));
            }
        }

        let created_at = self
            .created_at
            .max(whole_seconds(other.created_at.min(now))?);
        let mut merged = self.psbts.clone();
        let mut added = 0;
        for (txid, theirs) in &other.psbts {
            let ours = merged
                .get_mut(txid)
                .ok_or(BundleError::UnknownTransaction(*txid))?;
            added += block_payouts_tx::merge(deployment, ours, theirs)
                .map_err(|error| BundleError::Transaction { txid: *txid, error })?;
        }

        self.psbts = merged;
        self.created_at = created_at;

        Ok(added)
    }

    /// Adds the valid signatures of `signed` (for example a PSBT that the Ledger just signed) to
    /// the PSBT of the same transaction. Returns how many were added. Refuses a PSBT of another
    /// transaction or with other spent outputs.
    pub fn merge_psbt(
        &mut self,
        deployment: &Deployment,
        signed: &Psbt,
    ) -> Result<usize, BundleError> {
        let txid = signed.unsigned_tx.compute_txid();
        let ours = self
            .psbts
            .get_mut(&txid)
            .ok_or(BundleError::UnknownTransaction(txid))?;

        // Invariant: the unsigned transaction of a PSBT never changes; only signatures are added.
        if !same_transaction(ours, signed) {
            return Err(BundleError::TransactionChanged(txid));
        }

        block_payouts_tx::merge(deployment, ours, signed)
            .map_err(|error| BundleError::Transaction { txid, error })
    }

    /// Adds pasted signature text (`txid:input:xonly:sig64` per line) to the PSBT of `txid`.
    pub fn paste_signatures(
        &mut self,
        deployment: &Deployment,
        txid: &Txid,
        text: &str,
    ) -> Result<PasteOutcome, BundleError> {
        let psbt = self
            .psbts
            .get_mut(txid)
            .ok_or(BundleError::UnknownTransaction(*txid))?;

        Ok(block_payouts_tx::paste_signatures(deployment, psbt, text))
    }

    /// What a refresh asks Electrum about each PSBT: its transaction, and the spent outputs with
    /// their scripts to look for a conflicting spend.
    pub fn chain_checks(&self) -> Vec<ChainCheck> {
        self.psbts
            .iter()
            .map(|(txid, psbt)| ChainCheck {
                txid: *txid,
                inputs: psbt
                    .unsigned_tx
                    .input
                    .iter()
                    .zip(&psbt.inputs)
                    .filter_map(|(input, metadata)| {
                        Some((
                            input.previous_output,
                            metadata.witness_utxo.as_ref()?.script_pubkey.clone(),
                        ))
                    })
                    .collect(),
            })
            .collect()
    }

    /// The analysis of every PSBT, by transaction ID.
    pub fn analyses(
        &self,
        deployment: &Deployment,
    ) -> Result<BTreeMap<Txid, Analysis>, BundleError> {
        self.psbts
            .iter()
            .map(|(txid, psbt)| {
                block_payouts_tx::analyze(deployment, psbt)
                    .map(|analysis| (*txid, analysis))
                    .map_err(|error| BundleError::Transaction { txid: *txid, error })
            })
            .collect()
    }

    /// Where each PSBT belongs at `now`, and whether the bundle has ended, from chain facts that
    /// the caller reads for each transaction ID.
    pub fn classify(
        &self,
        now: SystemTime,
        mut facts: impl FnMut(&Txid) -> PsbtFacts,
    ) -> BundleStatus {
        let expired = self.is_expired(now);
        let facts: BTreeMap<Txid, PsbtFacts> =
            self.psbts.keys().map(|txid| (*txid, facts(txid))).collect();

        BundleStatus {
            ended: bundle_ended(expired, facts.values().copied()),
            final_past: facts
                .iter()
                .filter(|(_, psbt_facts)| FINAL_CONFIRMATIONS <= psbt_facts.confirmations)
                .map(|(txid, _)| *txid)
                .collect(),
            places: facts
                .into_iter()
                .map(|(txid, psbt_facts)| (txid, place(psbt_facts, expired)))
                .collect(),
        }
    }
}

// ── Stored bundles ───────────────────────────────────────────────────────────

/// A bundle read back from the caller's own store, where [`Bundle::to_file`] wrote it after
/// [`check_incoming`]. It is parsed and not checked again.
///
/// Invariant: if a [`Bundle`] exists, then its transactions and spent outputs passed
/// [`check_incoming`] or [`Bundle::create`]. So a stored bundle offers only what the deletion
/// rule needs, and becomes a [`Bundle`] only through [`StoredBundle::merge`] with a checked
/// bundle of the same transactions and spent outputs.
#[derive(Debug, Clone)]
pub struct StoredBundle(Bundle);

impl StoredBundle {
    pub fn from_file(file: &BundleFile) -> Result<Self, bitcoin::psbt::PsbtParseError> {
        let mut psbts = BTreeMap::new();
        for text in &file.psbts {
            let psbt: Psbt = text.trim().parse()?;
            psbts.insert(psbt.unsigned_tx.compute_txid(), psbt);
        }

        Ok(Self(Bundle {
            id: BundleId::from_txids(psbts.keys().copied()),
            network: file.network,
            created_at: file.created_at,
            psbts,
        }))
    }

    pub fn id(&self) -> BundleId {
        self.0.id
    }

    pub fn txids(&self) -> impl Iterator<Item = Txid> + '_ {
        self.0.txids()
    }

    pub fn chain_checks(&self) -> Vec<ChainCheck> {
        self.0.chain_checks()
    }

    pub fn classify(&self, now: SystemTime, facts: impl FnMut(&Txid) -> PsbtFacts) -> BundleStatus {
        self.0.classify(now, facts)
    }

    /// Merges the checked `upload` into this stored copy ([`Bundle::merge`]), which refuses an
    /// upload whose transactions or spent outputs differ from the stored ones.
    pub fn merge(
        mut self,
        deployment: &Deployment,
        upload: &Bundle,
        now: SystemTime,
    ) -> Result<Bundle, BundleError> {
        self.0.merge(deployment, upload, now)?;

        Ok(self.0)
    }
}

// ── Incoming bundles ─────────────────────────────────────────────────────────

/// A bundle that passed [`check_incoming`], merged with the receiver's copy if it had one.
#[derive(Debug, Clone)]
pub struct ReceivedBundle {
    /// The bundle to keep in place of the receiver's copy.
    pub bundle: Bundle,
    /// Whether the receiver already held a copy of this bundle.
    pub was_known: bool,
    /// Signatures that the incoming copy added to the receiver's copy (0 for a new bundle).
    pub added_signatures: usize,
}

/// Checks a bundle that arrives from a file, from the coordinator or (on the coordinator) from an
/// app, and merges it into the receiver's copy. The app and the coordinator both take bundles in
/// through this function only.
///
/// Checks the type, version and network, every PSBT ([`block_payouts_tx::import_psbt`]), that no
/// transaction is listed twice, and every input against Bitcoin ([`check_inputs`]). Computes the
/// bundle ID from the PSBTs and cuts a creation timestamp in the future to `now`. `existing`
/// returns the receiver's copy of the bundle with that ID, if any; the incoming copy is merged
/// into it ([`Bundle::merge`]).
pub fn check_incoming(
    deployment: &Deployment,
    file: BundleFile,
    now: SystemTime,
    chain: &mut impl OutputLookup,
    existing: impl FnOnce(&BundleId) -> Option<Bundle>,
) -> Result<ReceivedBundle, BundleError> {
    if file.bundle_type != BUNDLE_TYPE {
        return Err(BundleError::WrongType);
    }

    if file.version != BUNDLE_VERSION {
        return Err(BundleError::WrongVersion(file.version));
    }

    if file.network != deployment.network() {
        return Err(BundleError::WrongNetwork {
            expected: deployment.network(),
            found: file.network,
        });
    }

    let created_at = whole_seconds(file.created_at.min(now))?;
    let incoming = Bundle::checked(deployment, created_at, file.psbts, chain)?;

    match existing(&incoming.id) {
        Some(mut bundle) => {
            let added_signatures = bundle.merge(deployment, &incoming, now)?;

            Ok(ReceivedBundle {
                bundle,
                was_known: true,
                added_signatures,
            })
        }
        None => Ok(ReceivedBundle {
            bundle: incoming,
            was_known: false,
            added_signatures: 0,
        }),
    }
}

// ── Pending and Past ─────────────────────────────────────────────────────────

/// What the caller's Electrum server and the PSBT itself say about one PSBT, read on every
/// refresh. Never stored, never synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PsbtFacts {
    /// Confirmations of the PSBT's own transaction as Electrum reports them: 1 in the tip block,
    /// 0 while it is not in a block (in the mempool or unknown).
    pub confirmations: u64,
    /// The most confirmations of another transaction that spends an input of the PSBT; 0 while no
    /// such transaction is in a block. A conflicting spend in the mempool counts as 0.
    pub conflict_confirmations: u64,
    /// Whether the PSBT has every signature it needs ([`Analysis::is_complete`]).
    pub fully_signed: bool,
}

/// Where a PSBT belongs at one refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "place")]
pub enum PsbtPlace {
    /// Shown in Pending inside its bundle. A fully signed one is broadcast by every app that sees
    /// it and offers "Rebroadcast" and "Export transaction".
    #[serde(rename_all = "camelCase")]
    Pending { fully_signed: bool },
    /// Confirmed on Bitcoin: shown in Past as a single transaction, without buttons.
    Past,
    /// An input is spent in another confirmed transaction: shown nowhere, but kept in its bundle
    /// in case a reorganization undoes that spend.
    Hidden,
    /// Not confirmed, and the bundle expired: shown nowhere; it goes with the bundle.
    Expired,
}

/// Where a PSBT belongs. Pure; a reorganization that lowers `confirmations` to 0 makes a Past
/// transaction pending again (unless its bundle expired). This does not reach a transaction in a
/// party's Past list: the caller passes final facts for it and never asks Electrum again.
pub fn place(facts: PsbtFacts, bundle_expired: bool) -> PsbtPlace {
    if 0 < facts.confirmations {
        return PsbtPlace::Past;
    }

    if 0 < facts.conflict_confirmations {
        return PsbtPlace::Hidden;
    }

    if bundle_expired {
        return PsbtPlace::Expired;
    }

    PsbtPlace::Pending {
        fully_signed: facts.fully_signed,
    }
}

/// Whether this pass found the transaction or a conflicting spend at [`FINAL_CONFIRMATIONS`].
fn is_final(facts: PsbtFacts) -> bool {
    FINAL_CONFIRMATIONS <= facts.confirmations
        || FINAL_CONFIRMATIONS <= facts.conflict_confirmations
}

/// Whether a PSBT's own transaction is in a block but not yet [`FINAL_CONFIRMATIONS`] deep.
fn is_confirming(facts: PsbtFacts) -> bool {
    0 < facts.confirmations && facts.confirmations < FINAL_CONFIRMATIONS
}

/// A bundle ends when all transactions are final, or on expiry if none has 1 to 5 confirmations.
/// [`crate::past::end_bundles`] moves its final transactions to Past.
pub fn bundle_ended(bundle_expired: bool, facts: impl IntoIterator<Item = PsbtFacts>) -> bool {
    let facts: Vec<PsbtFacts> = facts.into_iter().collect();

    if facts.iter().copied().all(is_final) {
        return true;
    }

    bundle_expired && !facts.iter().copied().any(is_confirming)
}

/// Where each PSBT of a bundle belongs at one refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleStatus {
    /// See [`bundle_ended`].
    pub ended: bool,
    pub places: BTreeMap<Txid, PsbtPlace>,
    /// PSBTs whose own transaction has [`FINAL_CONFIRMATIONS`]: they move to Past when the bundle
    /// is deleted. The others are dropped then.
    pub final_past: BTreeSet<Txid>,
}

// ── Shared inputs ────────────────────────────────────────────────────────────

/// What kind of input two or more PSBTs share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SharedInputKind {
    /// A claim's admin payout connector.
    Claim,
    /// An Admin Wallet coin that pays the fee.
    FeeCoin,
}

/// An input spent by two or more PSBTs. A notice, not an error: every PSBT stays, Bitcoin confirms
/// at most one of them, and the others are hidden once it confirms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedInput {
    pub outpoint: OutPoint,
    pub kind: SharedInputKind,
    /// The PSBTs that spend it, ascending.
    pub txids: Vec<Txid>,
}

/// Every input that two or more of the given PSBTs spend, ascending by outpoint. Pass the
/// analyses of every PSBT the caller shows in Pending, across bundles.
pub fn shared_inputs<'a>(analyses: impl IntoIterator<Item = &'a Analysis>) -> Vec<SharedInput> {
    let mut spenders: BTreeMap<OutPoint, (SharedInputKind, BTreeSet<Txid>)> = BTreeMap::new();
    for analysis in analyses {
        let txid = analysis.block_payouts_txid();
        let claims = analysis
            .connector_inputs()
            .iter()
            .map(|input| (input.admin_payout_outpoint(), SharedInputKind::Claim));
        let fee_coins = analysis
            .fee_inputs()
            .iter()
            .map(|input| (input.outpoint(), SharedInputKind::FeeCoin));
        for (outpoint, kind) in claims.chain(fee_coins) {
            spenders
                .entry(outpoint)
                .or_insert_with(|| (kind, BTreeSet::new()))
                .1
                .insert(txid);
        }
    }

    spenders
        .into_iter()
        .filter(|(_, (_, txids))| 1 < txids.len())
        .map(|(outpoint, (kind, txids))| SharedInput {
            outpoint,
            kind,
            txids: txids.into_iter().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block_payouts_tx::analyze;
    use crate::test_support::*;

    const ONE_SECOND: Duration = Duration::from_secs(1);

    impl Setup {
        fn bundle(&mut self, psbts: Vec<Psbt>) -> Bundle {
            Bundle::create(&self.deployment, self.created_at, psbts, &mut self.chain).unwrap()
        }

        fn receive(
            &mut self,
            file: BundleFile,
            now: SystemTime,
            existing: Option<Bundle>,
        ) -> Result<ReceivedBundle, BundleError> {
            check_incoming(&self.deployment, file, now, &mut self.chain, |_| existing)
        }
    }

    #[test]
    fn the_bundle_id_depends_only_on_the_transaction_ids() {
        let mut setup = setup();
        let forward = setup.bundle(vec![setup.single.clone(), setup.pair.clone()]);
        let backward = setup.bundle(vec![setup.pair.clone(), setup.single.clone()]);
        assert_eq!(forward.id(), backward.id());
        assert_eq!(
            forward.id(),
            BundleId::from_txids([
                setup.pair.unsigned_tx.compute_txid(),
                setup.single.unsigned_tx.compute_txid(),
            ])
        );

        let mut signed = setup.single.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 0);
        let with_signature = setup.bundle(vec![signed, setup.pair.clone()]);
        assert_eq!(forward.id(), with_signature.id());

        let smaller = setup.bundle(vec![setup.single.clone()]);
        assert_ne!(forward.id(), smaller.id());

        let text = forward.to_file().to_json();
        let received = setup
            .receive(
                BundleFile::from_json(&text).unwrap(),
                setup.created_at,
                None,
            )
            .unwrap();
        assert!(!received.was_known);
        assert_eq!(received.bundle, forward);
        assert_eq!(
            forward.id().to_string().parse::<BundleId>().unwrap(),
            forward.id()
        );
    }

    #[test]
    fn merging_unions_signatures_and_keeps_the_later_timestamp_up_to_now() {
        let mut setup = setup();
        let mut by_first_admin = setup.single.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut by_first_admin, 0);
        let mut by_second_admin = setup.single.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut by_second_admin, 1);
        let ours = setup.bundle(vec![by_first_admin, setup.pair.clone()]);
        let theirs = setup.bundle(vec![by_second_admin, setup.pair.clone()]);

        // A copy from the future counts as the receiver's now.
        let now = setup.created_at + 50 * ONE_SECOND;
        let mut file = theirs.to_file();
        file.created_at = setup.created_at + 100 * ONE_SECOND;
        let received = setup.receive(file, now, Some(ours.clone())).unwrap();
        assert!(received.was_known);
        assert_eq!(received.added_signatures, 1);
        assert_eq!(received.bundle.created_at(), now);
        let txid = setup.single.unsigned_tx.compute_txid();
        let merged = analyze(&setup.deployment, received.bundle.psbt(&txid).unwrap()).unwrap();
        assert_eq!(merged.signers(), vec![0, 1]);
        assert!(merged.has_quorum());

        // An older copy never shortens the bundle's life; merging again adds nothing.
        let mut older = received.bundle.to_file();
        older.created_at = setup.created_at - 100 * ONE_SECOND;
        let again = setup
            .receive(older, now, Some(received.bundle.clone()))
            .unwrap();
        assert_eq!(again.added_signatures, 0);
        assert_eq!(again.bundle, received.bundle);

        // A new bundle from the future is cut to now as well.
        let mut future = ours.to_file();
        future.created_at = setup.created_at + 100 * ONE_SECOND;
        let cut = setup.receive(future, now, None).unwrap();
        assert_eq!(cut.bundle.created_at(), now);
    }

    #[test]
    fn merging_refuses_a_changed_transaction_and_changes_nothing() {
        let mut setup = setup();
        let ours = setup.bundle(vec![setup.single.clone(), setup.pair.clone()]);
        let txid = setup.single.unsigned_tx.compute_txid();

        let mut other_outputs = ours.clone();
        other_outputs
            .psbts
            .get_mut(&txid)
            .unwrap()
            .unsigned_tx
            .output[0]
            .value = bitcoin::Amount::from_sat(48_000);
        let mut other_amounts = ours.clone();
        other_amounts.psbts.get_mut(&txid).unwrap().inputs[1]
            .witness_utxo
            .as_mut()
            .unwrap()
            .value = bitcoin::Amount::from_sat(60_000);

        for changed in [other_outputs, other_amounts] {
            let mut merged = ours.clone();
            assert_eq!(
                merged.merge(&setup.deployment, &changed, setup.created_at),
                Err(BundleError::TransactionChanged(txid))
            );
            assert_eq!(merged, ours);
        }

        let mut changed_psbt = setup.single.clone();
        changed_psbt.inputs[1].witness_utxo.as_mut().unwrap().value =
            bitcoin::Amount::from_sat(60_000);
        let mut merged = ours.clone();
        assert_eq!(
            merged.merge_psbt(&setup.deployment, &changed_psbt),
            Err(BundleError::TransactionChanged(txid))
        );

        let foreign = psbt_for(
            &setup.fixture,
            &setup.deployment,
            &[&setup.games[0]],
            &fee_coin(&setup.fixture, 0, 2, 50_000),
        );
        assert_eq!(
            merged.merge_psbt(&setup.deployment, &foreign),
            Err(BundleError::UnknownTransaction(
                foreign.unsigned_tx.compute_txid()
            ))
        );

        let smaller = setup.bundle(vec![setup.single.clone()]);
        assert_eq!(
            merged.merge(&setup.deployment, &smaller, setup.created_at),
            Err(BundleError::DifferentBundles(ours.id(), smaller.id()))
        );
        assert_eq!(merged, ours);
    }

    struct Unreachable;

    impl OutputLookup for Unreachable {
        type Error = &'static str;

        fn output(&mut self, _outpoint: OutPoint) -> Result<Option<TxOut>, Self::Error> {
            Err("connection refused")
        }
    }

    #[test]
    fn inputs_must_equal_the_outputs_bitcoin_reports() {
        let mut setup = setup();
        let txid = setup.single.unsigned_tx.compute_txid();
        let fee_outpoint = setup.single.unsigned_tx.input[1].previous_output;
        assert_eq!(check_inputs(&setup.single, &mut setup.chain), Ok(()));

        let mut other_amount = setup.chain.clone();
        other_amount.get_mut(&fee_outpoint).unwrap().value = bitcoin::Amount::from_sat(1);
        assert_eq!(
            check_inputs(&setup.single, &mut other_amount),
            Err(BundleError::InputMismatch {
                txid,
                outpoint: fee_outpoint
            })
        );

        let mut other_script = setup.chain.clone();
        other_script.get_mut(&fee_outpoint).unwrap().script_pubkey = bitcoin::ScriptBuf::new();
        assert!(matches!(
            check_inputs(&setup.single, &mut other_script),
            Err(BundleError::InputMismatch { .. })
        ));

        let mut unknown = setup.chain.clone();
        unknown.remove(&fee_outpoint);
        assert_eq!(
            check_inputs(&setup.single, &mut unknown),
            Err(BundleError::UnknownInput {
                txid,
                outpoint: fee_outpoint
            })
        );

        assert_eq!(
            check_inputs(&setup.single, &mut Unreachable),
            Err(BundleError::ChainUnavailable("connection refused".into()))
        );

        let mut wrong_parent = setup.single.clone();
        wrong_parent.inputs[1].non_witness_utxo = Some(setup.pair.unsigned_tx.clone());
        assert!(matches!(
            check_inputs(&wrong_parent, &mut setup.chain),
            Err(BundleError::InputMismatch { .. })
        ));

        // The same refusal on every way in.
        let created_at = setup.created_at;
        assert!(Bundle::create(
            &setup.deployment,
            created_at,
            vec![setup.single.clone()],
            &mut other_amount
        )
        .is_err());
        let file = setup.bundle(vec![setup.single.clone()]).to_file();
        assert!(check_incoming(
            &setup.deployment,
            file,
            created_at,
            &mut other_amount,
            |_| None
        )
        .is_err());
    }

    #[test]
    fn incoming_files_must_have_the_right_type_version_network_and_transactions() {
        let mut setup = setup();
        let file = setup.bundle(vec![setup.single.clone()]).to_file();
        let now = setup.created_at;

        let mut wrong_type = file.clone();
        wrong_type.bundle_type = "strata-false-claim-report".into();
        assert_eq!(
            setup.receive(wrong_type, now, None).unwrap_err(),
            BundleError::WrongType
        );

        let mut wrong_version = file.clone();
        wrong_version.version = 2;
        assert_eq!(
            setup.receive(wrong_version, now, None).unwrap_err(),
            BundleError::WrongVersion(2)
        );

        let mut wrong_network = file.clone();
        wrong_network.network = Network::Bitcoin;
        assert_eq!(
            setup.receive(wrong_network, now, None).unwrap_err(),
            BundleError::WrongNetwork {
                expected: Network::Regtest,
                found: Network::Bitcoin
            }
        );

        let mut empty = file.clone();
        empty.psbts.clear();
        assert_eq!(
            setup.receive(empty, now, None).unwrap_err(),
            BundleError::Empty
        );

        let mut twice = file.clone();
        twice.psbts.push(file.psbts[0].clone());
        assert_eq!(
            setup.receive(twice, now, None).unwrap_err(),
            BundleError::DuplicateTransaction(setup.single.unsigned_tx.compute_txid())
        );

        let mut garbage = file.clone();
        garbage.psbts.push("not a PSBT".into());
        assert!(matches!(
            setup.receive(garbage, now, None).unwrap_err(),
            BundleError::Psbt { position: 1, .. }
        ));

        assert!(matches!(
            BundleFile::from_json(r#"{"type":"strata-block-payouts-bundle","extra":1}"#),
            Err(BundleError::NotJson(_))
        ));
    }

    #[test]
    fn a_psbt_whose_change_is_no_admin_wallet_change_is_refused() {
        let mut setup = setup();
        let mut foreign_change = setup.single.clone();
        foreign_change.outputs[0].tap_key_origins.clear();
        let created_at = setup.created_at;
        assert!(matches!(
            Bundle::create(
                &setup.deployment,
                created_at,
                vec![foreign_change.clone()],
                &mut setup.chain
            ),
            Err(BundleError::Psbt { position: 0, .. })
        ));

        let mut file = setup.bundle(vec![setup.single.clone()]).to_file();
        file.psbts = vec![foreign_change.to_string()];
        assert!(matches!(
            setup.receive(file, created_at, None),
            Err(BundleError::Psbt { position: 0, .. })
        ));
    }

    #[test]
    fn the_file_holds_type_version_network_timestamp_and_psbts_only() {
        let mut setup = setup();
        let bundle = setup.bundle(vec![setup.single.clone()]);
        let value = serde_json::to_value(bundle.to_file()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": BUNDLE_TYPE,
                "version": BUNDLE_VERSION,
                "network": "regtest",
                "createdAtUnixSeconds": CREATED_SECONDS,
                "psbts": [setup.single.to_string()],
            })
        );
    }

    #[test]
    fn a_bundle_expires_four_days_after_its_creation() {
        let mut setup = setup();
        let bundle = setup.bundle(vec![setup.single.clone()]);
        let created_at = setup.created_at;
        assert_eq!(bundle.expires_at(), Some(created_at + BUNDLE_LIFETIME));
        assert!(!bundle.is_expired(created_at - ONE_SECOND));
        assert!(!bundle.is_expired(created_at));
        assert!(!bundle.is_expired(created_at + BUNDLE_LIFETIME - ONE_SECOND));
        assert!(bundle.is_expired(created_at + BUNDLE_LIFETIME));
    }

    const UNCONFIRMED: PsbtFacts = PsbtFacts {
        confirmations: 0,
        conflict_confirmations: 0,
        fully_signed: true,
    };

    #[test]
    fn a_past_transaction_becomes_pending_again_after_a_reorganization() {
        let confirmed = PsbtFacts {
            confirmations: 1,
            ..UNCONFIRMED
        };
        assert_eq!(place(confirmed, false), PsbtPlace::Past);
        assert_eq!(place(confirmed, true), PsbtPlace::Past);
        assert!(!bundle_ended(false, [confirmed]));

        // The block is reorganized away: the transaction is pending again inside its bundle.
        assert_eq!(
            place(UNCONFIRMED, false),
            PsbtPlace::Pending { fully_signed: true }
        );
        // Unless the bundle has expired meanwhile.
        assert_eq!(place(UNCONFIRMED, true), PsbtPlace::Expired);
        // An expired bundle stays while a transaction has 1 to 5 confirmations.
        assert!(!bundle_ended(true, [confirmed]));
        assert!(bundle_ended(true, [UNCONFIRMED]));
    }

    #[test]
    fn spent_inputs_hide_a_transaction_and_final_depth_ends_the_bundle() {
        let conflicted = PsbtFacts {
            conflict_confirmations: 1,
            ..UNCONFIRMED
        };
        assert_eq!(place(conflicted, false), PsbtPlace::Hidden);
        assert_eq!(place(conflicted, true), PsbtPlace::Hidden);

        let almost_final = PsbtFacts {
            confirmations: FINAL_CONFIRMATIONS - 1,
            ..UNCONFIRMED
        };
        let final_past = PsbtFacts {
            confirmations: FINAL_CONFIRMATIONS,
            ..UNCONFIRMED
        };
        let final_conflict = PsbtFacts {
            conflict_confirmations: FINAL_CONFIRMATIONS,
            ..UNCONFIRMED
        };
        assert!(!bundle_ended(false, [final_past, almost_final]));
        assert!(!bundle_ended(false, [final_past, conflicted]));
        assert!(!bundle_ended(false, [final_past, UNCONFIRMED]));
        assert!(bundle_ended(false, [final_past, final_conflict]));

        let mut setup = setup();
        let bundle = setup.bundle(vec![setup.single.clone(), setup.pair.clone()]);
        let first = setup.single.unsigned_tx.compute_txid();
        let second = setup.pair.unsigned_tx.compute_txid();
        let status = bundle.classify(setup.created_at, |txid| {
            if txid == &first {
                final_past
            } else {
                conflicted
            }
        });
        assert!(!status.ended);
        assert_eq!(status.final_past, [first].into());
        assert_eq!(status.places[&first], PsbtPlace::Past);
        assert_eq!(status.places[&second], PsbtPlace::Hidden);
        let expired = bundle.classify(setup.created_at + BUNDLE_LIFETIME, |_| UNCONFIRMED);
        assert!(expired.ended);
        assert_eq!(expired.places[&first], PsbtPlace::Expired);
    }

    #[test]
    fn a_fee_coin_used_twice_is_a_notice() {
        let mut setup = setup();
        let coin = fee_coin(&setup.fixture, 0, 1, 50_000);
        let reused = psbt_for(&setup.fixture, &setup.deployment, &[&setup.games[1]], &coin);
        setup.chain.extend(chain_of(&[&reused]));
        let first = setup.bundle(vec![setup.single.clone()]);
        let second = setup.bundle(vec![reused.clone()]);
        let analyses: Vec<_> = [first, second]
            .iter()
            .flat_map(|bundle| bundle.analyses(&setup.deployment).unwrap().into_values())
            .collect();
        let mut txids = vec![
            setup.single.unsigned_tx.compute_txid(),
            reused.unsigned_tx.compute_txid(),
        ];
        txids.sort();
        assert_eq!(
            shared_inputs(&analyses),
            vec![SharedInput {
                outpoint: coin.outpoint(),
                kind: SharedInputKind::FeeCoin,
                txids,
            }]
        );
    }
}

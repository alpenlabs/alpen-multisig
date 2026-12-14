//! The payout admin's local database: the block payouts bundles and Past transactions that this
//! app holds while it runs, and the claims that checked false-claim reports cover. It lives in
//! memory only; closing the app deletes it. Online, the coordinator hands it back after sign-in.
//!
//! Invariants checked at run time here:
//!
//! - If a bundle enters this database, then it passed [`bundle::check_incoming`] (file import,
//!   coordinator list, coordinator upload answer) or [`Bundle::create`] ("Block payouts" dialog),
//!   so the amount and script of every input equal the spent output on Bitcoin, and a known
//!   bundle only gains signatures.
//! - If a PSBT is shown as verified or the Ledger is asked to sign it, then [`VerifiedClaims`] of
//!   this app covers every claim input ([`LocalDatabase::signable`]). "Verified" is never read from
//!   a bundle file or from the coordinator.
//! - If a transaction is listed in Past, then a chain check of this app found it confirmed: a held
//!   bundle's transaction on this refresh, a transaction of a deleted bundle with 6 confirmations,
//!   or a coordinator Past entry that this app checked ([`LocalDatabase::take_past`]).
//! - Upload: if the app has signed in to a coordinator since it started and a bundle is in the
//!   upload queue, then the bundle is not deleted ([`LocalDatabase::may_delete`]). A bundle
//!   leaves the queue only when the coordinator's answer holds every signature sent, or when the
//!   coordinator refused it for good.
//! - Pending, Past and hidden are computed on every refresh from chain facts
//!   ([`LocalDatabase::refresh`]); they are never stored in a bundle and never synced.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use bitcoin::{psbt::Psbt, OutPoint, Txid};
use payout_admin_core::block_payouts_tx::{self, Analysis, PasteOutcome};
use payout_admin_core::bundle::{
    self, Bundle, BundleError, BundleFile, BundleId, OutputLookup, PsbtFacts, PsbtPlace,
    SharedInput, FINAL_CONFIRMATIONS,
};
use payout_admin_core::past::{self, PastTransaction as PastEntry};
pub(crate) use payout_admin_core::past::{ChainCheck, ChainFacts};
use payout_admin_core::report::{Report, VerifiedReport};
use payout_admin_core::verification::VerifiedClaims;
use payout_admin_core::Deployment;

/// Where an incoming bundle file comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// An imported bundle file. Always checked; a new bundle or new signatures go to the
    /// coordinator on the next sync.
    File,
    /// A coordinator download or upload answer does not add to the app's upload queue.
    Coordinator,
}

/// What one incoming bundle file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Received {
    pub bundle_id: BundleId,
    pub was_known: bool,
    pub added_signatures: usize,
}

/// One row of the Past tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PastTransaction {
    pub txid: Txid,
    pub block_time: Option<SystemTime>,
}

/// One pending PSBT inside its bundle.
#[derive(Debug, Clone)]
pub(crate) struct PendingPsbt {
    pub txid: Txid,
    pub analysis: Analysis,
    pub verified: bool,
    /// For each claim input, in input order: whether checked false-claim reports cover it.
    pub claims_verified: Vec<bool>,
    pub fully_signed: bool,
    /// `None` until this app tried to broadcast it; then the error, if the attempt failed.
    pub broadcast: Option<Option<String>>,
}

/// A bundle with at least one pending PSBT.
#[derive(Debug, Clone)]
pub(crate) struct PendingBundle {
    pub id: BundleId,
    pub created_at: SystemTime,
    pub expires_at: Option<SystemTime>,
    pub psbts: Vec<PendingPsbt>,
}

/// The Pending and Past tabs at one refresh.
#[derive(Debug, Clone, Default)]
pub(crate) struct Refresh {
    pub pending: Vec<PendingBundle>,
    pub past: Vec<PastTransaction>,
    /// PSBTs that do not match the loaded payout configuration (other network or keys).
    pub hidden: usize,
    pub shared_inputs: Vec<SharedInput>,
}

/// The pending bundles, the Past transactions of deleted bundles and the verified claims of this
/// app.
#[derive(Debug, Default)]
pub(crate) struct LocalDatabase {
    bundles: BTreeMap<BundleId, Bundle>,
    /// Past transactions of deleted bundles and checked coordinator Past entries, with the
    /// block time this app read. Entries stay here even when a held bundle includes them.
    past: BTreeMap<Txid, PastEntry>,
    verified: VerifiedClaims,
    /// The upload queue: bundles that the coordinator has not received in their current form.
    unsynced: BTreeSet<BundleId>,
    /// Whether the app signed in to a coordinator since it started.
    signed_in: bool,
    /// The result of this app's last broadcast of each transaction. Never synced.
    broadcasts: BTreeMap<Txid, Result<(), String>>,
    /// Transactions that the last refresh found confirmed or hidden by a confirmed conflicting
    /// spend; their claims are no longer held by a pending PSBT. A bundle added since then
    /// counts as pending until the next refresh.
    not_pending: BTreeSet<Txid>,
}

/// Whether a held bundle belongs to the loaded payout configuration: the same network, and every
/// PSBT analyzes against its signers.toml and N/N keys. Only such bundles are shown and uploaded.
fn belongs_to(bundle: &Bundle, deployment: &Deployment) -> bool {
    bundle.network() == deployment.network() && bundle.analyses(deployment).is_ok()
}

/// Whether the bundle may become valid later: the receiver's Electrum server could not be asked
/// or does not know an input yet.
pub(crate) fn is_retryable(error: &BundleError) -> bool {
    matches!(
        error,
        BundleError::ChainUnavailable(_) | BundleError::UnknownInput { .. }
    )
}

impl LocalDatabase {
    /// Takes an incoming bundle file in through [`bundle::check_incoming`] and merges it into the
    /// held copy. Returns `None` for a coordinator file identical to the held copy.
    /// If data comes from the coordinator, then the app stores it only after its own check
    /// passed, merged into its bundles or Past list. It stores nothing else about that data.
    pub(crate) fn receive(
        &mut self,
        deployment: &Deployment,
        file: BundleFile,
        now: SystemTime,
        chain: &mut impl OutputLookup,
        source: Source,
    ) -> Result<Option<Received>, BundleError> {
        if source == Source::Coordinator && self.holds_file(&file) {
            return Ok(None);
        }

        let received = bundle::check_incoming(deployment, file, now, chain, |id| {
            self.bundles.get(id).cloned()
        })?;
        let bundle_id = received.bundle.id();
        let extended = self
            .bundles
            .get(&bundle_id)
            .is_some_and(|held| held.created_at() < received.bundle.created_at());
        self.bundles.insert(bundle_id, received.bundle);

        if source == Source::File
            && (!received.was_known || 0 < received.added_signatures || extended)
        {
            self.unsynced.insert(bundle_id);
        }

        Ok(Some(Received {
            bundle_id,
            was_known: received.was_known,
            added_signatures: received.added_signatures,
        }))
    }

    /// Adds the bundle that a "Block payouts" dialog created ([`Bundle::create`]). An identical
    /// bundle that is already held is merged instead.
    pub(crate) fn add_created(
        &mut self,
        deployment: &Deployment,
        bundle: Bundle,
        now: SystemTime,
    ) -> Result<BundleId, BundleError> {
        let bundle_id = bundle.id();

        match self.bundles.get_mut(&bundle_id) {
            Some(held) => {
                held.merge(deployment, &bundle, now)?;
            }
            None => {
                self.bundles.insert(bundle_id, bundle);
            }
        }

        self.unsynced.insert(bundle_id);

        Ok(bundle_id)
    }

    /// Upload invariant: if the app has signed in to a coordinator since it started and the
    /// bundle is in the upload queue, then the bundle is not deleted, even if it ended. An app
    /// that never signs in deletes as usual; its database dies when it closes.
    fn may_delete(&self, bundle_id: &BundleId) -> bool {
        !(self.signed_in && self.unsynced.contains(bundle_id))
    }

    pub(crate) fn holds_bundles(&self) -> bool {
        !self.bundles.is_empty() || !self.past.is_empty()
    }

    /// At sign-in: every held bundle of the loaded payout configuration goes to the coordinator on
    /// the next sync. Bundles of another network or signers.toml are not uploaded to this
    /// coordinator, but stay queued if they were, for a later sign-in to their own. From now on, a
    /// queued bundle is not deleted ([`Self::may_delete`]).
    pub(crate) fn mark_all_unsynced(&mut self, deployment: &Deployment) {
        self.signed_in = true;
        let eligible: Vec<BundleId> = self
            .bundles
            .iter()
            .filter(|(_, bundle)| belongs_to(bundle, deployment))
            .map(|(id, _)| *id)
            .collect();
        self.unsynced.extend(eligible);
    }

    /// The bundles to upload: those of the loaded payout configuration that the coordinator has
    /// not received in their current form.
    pub(crate) fn unsynced(&self, deployment: &Deployment) -> Vec<Bundle> {
        self.unsynced
            .iter()
            .filter_map(|id| self.bundles.get(id))
            .filter(|bundle| belongs_to(bundle, deployment))
            .cloned()
            .collect()
    }

    /// The coordinator refused an upload of this bundle for good, as an invalid bundle. The
    /// bundle leaves the upload queue without an acknowledgment; any other failure keeps it
    /// queued.
    pub(crate) fn refused_upload(&mut self, bundle_id: &BundleId) {
        self.unsynced.remove(bundle_id);
    }

    /// Takes in the coordinator's answer to the upload of `sent` through the same checks as every
    /// coordinator file. Returns whether the bundle left the upload queue: only if the answer is
    /// the same bundle and holds every signature that `sent` carried.
    pub(crate) fn receive_reply(
        &mut self,
        deployment: &Deployment,
        sent: &Bundle,
        reply: BundleFile,
        now: SystemTime,
        chain: &mut impl OutputLookup,
    ) -> Result<bool, BundleError> {
        let answer = bundle::check_incoming(deployment, reply.clone(), now, chain, |_| None)?;
        let mut probe = answer.bundle;
        let complete = probe.id() == sent.id() && probe.merge(deployment, sent, now)? == 0;
        self.receive(deployment, reply, now, chain, Source::Coordinator)?;

        if complete {
            self.unsynced.remove(&sent.id());
        }

        Ok(complete)
    }

    /// Only an exact match with the app's checked copy can skip input verification.
    pub(crate) fn holds_file(&self, file: &BundleFile) -> bool {
        let id = BundleId::from_txids(file.txids());

        self.bundles
            .get(&id)
            .is_some_and(|bundle| bundle.to_file() == *file)
    }

    /// The coordinator's Past entries that this app's Past list does not have yet.
    pub(crate) fn past_to_check(&self, entries: &[PastEntry]) -> Vec<Txid> {
        entries
            .iter()
            .map(|entry| entry.txid)
            .filter(|txid| !self.past.contains_key(txid))
            .collect()
    }

    /// If this app takes a coordinator Past entry, then its own Electrum server found the
    /// transaction 6 deep ([`FINAL_CONFIRMATIONS`]). So every entry of the Past list is final,
    /// which [`Self::refresh`] relies on. Keep the locally checked block time.
    pub(crate) fn take_past(&mut self, checked: &BTreeMap<Txid, ChainFacts>) {
        for (txid, chain) in checked {
            if FINAL_CONFIRMATIONS <= chain.confirmations {
                self.past.entry(*txid).or_insert(PastEntry {
                    txid: *txid,
                    block_time: chain.block_time,
                });
            }
        }
    }

    pub(crate) fn bundle(&self, bundle_id: &BundleId) -> Option<&Bundle> {
        self.bundles.get(bundle_id)
    }

    /// The PSBT of `txid` in the held bundle `bundle_id`. Two bundles can hold the same
    /// transaction with different signatures, so every row action names its bundle.
    pub(crate) fn psbt(&self, bundle_id: &BundleId, txid: &Txid) -> Option<&Psbt> {
        self.bundles.get(bundle_id)?.psbt(txid)
    }

    /// Every PSBT of a bundle that has not expired at `now`, plus nothing else. Its inputs are
    /// spoken for: by a pending transaction, or by a confirmed one that already spent them.
    pub(crate) fn live_psbts(&self, now: SystemTime) -> impl Iterator<Item = &Psbt> {
        self.bundles
            .values()
            .filter(move |bundle| !bundle.is_expired(now))
            .flat_map(|bundle| bundle.psbts().values())
    }

    /// Adds the PSBT that the Ledger just signed to its PSBT in the held bundle `bundle_id`.
    /// Returns how many signatures were added.
    pub(crate) fn merge_signed(
        &mut self,
        deployment: &Deployment,
        bundle_id: &BundleId,
        signed: &Psbt,
    ) -> Result<usize, BundleError> {
        let txid = signed.unsigned_tx.compute_txid();
        let bundle = self
            .bundles
            .get_mut(bundle_id)
            .ok_or(BundleError::UnknownTransaction(txid))?;
        let added = bundle.merge_psbt(deployment, signed)?;

        if 0 < added {
            self.unsynced.insert(*bundle_id);
        }

        Ok(added)
    }

    /// Adds pasted signature text to the PSBT of `txid` in the held bundle `bundle_id`.
    pub(crate) fn paste_signatures(
        &mut self,
        deployment: &Deployment,
        bundle_id: &BundleId,
        txid: &Txid,
        text: &str,
    ) -> Result<PasteOutcome, BundleError> {
        let bundle = self
            .bundles
            .get_mut(bundle_id)
            .ok_or(BundleError::UnknownTransaction(*txid))?;
        let outcome = bundle.paste_signatures(deployment, txid, text)?;

        if !outcome.added().is_empty() {
            self.unsynced.insert(*bundle_id);
        }

        Ok(outcome)
    }

    /// Records the claims of the false-claim reports that the report check found valid. Returns
    /// the claims that were not covered before.
    pub(crate) fn record_reports(&mut self, reports: &[VerifiedReport]) -> Vec<OutPoint> {
        self.verified.record(reports)
    }

    /// The claims in `claims` that no pending PSBT spends: no PSBT of a held bundle that has not
    /// expired, apart from those that the last refresh found confirmed or hidden.
    pub(crate) fn leftover_claims(
        &self,
        deployment: &Deployment,
        now: SystemTime,
        claims: impl IntoIterator<Item = OutPoint>,
    ) -> Vec<OutPoint> {
        let held: BTreeSet<OutPoint> = self
            .live_psbts(now)
            .filter(|psbt| !self.not_pending.contains(&psbt.unsigned_tx.compute_txid()))
            .filter_map(|psbt| block_payouts_tx::analyze(deployment, psbt).ok())
            .flat_map(|analysis| {
                analysis
                    .connector_inputs()
                    .iter()
                    .map(|input| input.admin_payout_outpoint())
                    .collect::<Vec<_>>()
            })
            .collect();
        let leftovers: BTreeSet<OutPoint> = claims
            .into_iter()
            .filter(|claim| !held.contains(claim))
            .collect();

        leftovers.into_iter().collect()
    }

    /// The PSBT of `txid` in the held bundle `bundle_id` if the Ledger may sign it: the bundle has
    /// not expired, and checked false-claim reports cover every claim input (signing invariant).
    /// Also returns those false-claim reports, for the check against Electrum right before the
    /// Ledger prompt.
    pub(crate) fn signable(
        &self,
        deployment: &Deployment,
        bundle_id: &BundleId,
        txid: &Txid,
        now: SystemTime,
    ) -> Result<(Psbt, Analysis, Vec<Report>), String> {
        let psbt = self
            .psbt(bundle_id, txid)
            .ok_or("The block payouts transaction is no longer pending")?;

        if self
            .bundles
            .get(bundle_id)
            .is_none_or(|bundle| bundle.is_expired(now))
        {
            return Err("The bundle of this block payouts transaction expired".into());
        }

        let analysis =
            block_payouts_tx::analyze(deployment, psbt).map_err(|error| error.to_string())?;

        let Some(reports) = self.verified.reports_for(&analysis) else {
            return Err(
                "Verify the false-claim reports of every claim in this transaction first".into(),
            );
        };

        Ok((psbt.clone(), analysis, reports))
    }

    /// The transactions outside the Past list whose chain facts the next refresh needs.
    pub(crate) fn chain_checks(&self) -> Vec<ChainCheck> {
        past::confirmation_checks(
            self.bundles.values().flat_map(Bundle::chain_checks),
            |txid| self.past.contains_key(txid),
        )
    }

    /// Sorts every PSBT using this refresh's chain facts and deletes ended bundles.
    /// If a transaction is in the Past list, then it stays there, counts as final for every
    /// bundle that holds it, and is never shown as pending.
    pub(crate) fn refresh(
        &mut self,
        deployment: &Deployment,
        now: SystemTime,
        facts: &BTreeMap<Txid, ChainFacts>,
    ) -> Refresh {
        let mut refresh = Refresh::default();
        let mut past: BTreeMap<Txid, Option<SystemTime>> = BTreeMap::new();
        let mut statuses = BTreeMap::new();
        self.not_pending.clear();
        for (bundle_id, bundle) in &self.bundles {
            let analyses = if belongs_to(bundle, deployment) {
                bundle.analyses(deployment).ok()
            } else {
                None
            };
            let Some(analyses) = analyses else {
                refresh.hidden += bundle.psbts().len();

                continue;
            };
            let status = bundle.classify(now, |txid| {
                let chain = self
                    .past
                    .get(txid)
                    .map(PastEntry::final_facts)
                    .or_else(|| facts.get(txid).copied())
                    .unwrap_or_default();

                PsbtFacts {
                    confirmations: chain.confirmations,
                    conflict_confirmations: chain.conflict_confirmations,
                    fully_signed: analyses.get(txid).is_some_and(Analysis::is_complete),
                }
            });
            let mut psbts = Vec::new();
            for (txid, place) in &status.places {
                let Some(analysis) = analyses.get(txid) else {
                    continue;
                };

                if matches!(place, PsbtPlace::Past | PsbtPlace::Hidden) {
                    self.not_pending.insert(*txid);
                }

                match place {
                    PsbtPlace::Past => {
                        past.insert(*txid, facts.get(txid).and_then(|chain| chain.block_time));
                    }
                    PsbtPlace::Pending { fully_signed } => psbts.push(PendingPsbt {
                        txid: *txid,
                        verified: self.verified.is_verified(analysis),
                        claims_verified: analysis
                            .connector_inputs()
                            .iter()
                            .map(|input| self.verified.covers(&input.admin_payout_outpoint()))
                            .collect(),
                        fully_signed: *fully_signed,
                        broadcast: self.broadcasts.get(txid).map(|result| result.clone().err()),
                        analysis: analysis.clone(),
                    }),
                    PsbtPlace::Hidden | PsbtPlace::Expired => {}
                }
            }

            if !psbts.is_empty() {
                refresh.pending.push(PendingBundle {
                    id: *bundle_id,
                    created_at: bundle.created_at(),
                    expires_at: bundle.expires_at(),
                    psbts,
                });
            }

            statuses.insert(*bundle_id, status);
        }

        let held: BTreeMap<BundleId, BTreeSet<Txid>> = self
            .bundles
            .iter()
            .map(|(bundle_id, bundle)| (*bundle_id, bundle.txids().collect()))
            .collect();
        let ending = past::end_bundles(&held, &statuses, facts, |bundle_id| {
            self.may_delete(bundle_id)
        });
        for bundle_id in &ending.deleted {
            // Upload invariant, checked again where the bundle goes.
            if !self.may_delete(bundle_id) {
                continue;
            }

            if let Some(bundle) = self.bundles.remove(bundle_id) {
                for txid in bundle.txids() {
                    self.broadcasts.remove(&txid);
                }
            }

            self.unsynced.remove(bundle_id);
        }

        for entry in ending.past {
            self.past.entry(entry.txid).or_insert(entry);
        }

        for entry in self.past.values() {
            past.insert(entry.txid, entry.block_time);
        }

        refresh.past = past
            .into_iter()
            .map(|(txid, block_time)| PastTransaction { txid, block_time })
            .collect();
        refresh.shared_inputs = bundle::shared_inputs(
            refresh
                .pending
                .iter()
                .flat_map(|pending| pending.psbts.iter().map(|psbt| &psbt.analysis)),
        );

        refresh
    }

    /// Fully signed pending PSBTs that this app has not broadcast yet, each from the bundle in
    /// which it is fully signed. Every app that sees one broadcasts it.
    pub(crate) fn broadcast_due(&self, refresh: &Refresh) -> Vec<(Txid, Psbt)> {
        let mut due = BTreeMap::new();
        for pending in &refresh.pending {
            for psbt in &pending.psbts {
                if !psbt.fully_signed || self.broadcasts.contains_key(&psbt.txid) {
                    continue;
                }

                if let Some(held) = self.psbt(&pending.id, &psbt.txid) {
                    due.entry(psbt.txid).or_insert_with(|| held.clone());
                }
            }
        }

        due.into_iter().collect()
    }

    pub(crate) fn record_broadcast(&mut self, txid: Txid, result: Result<(), String>) {
        self.broadcasts.insert(txid, result);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{Duration, UNIX_EPOCH};

    use bitcoin::hashes::Hash;
    use payout_admin_core::block_payouts_tx::{build_psbt, ConnectorRef};
    use payout_admin_core::bundle::BUNDLE_LIFETIME;
    use payout_admin_core::report;
    use payout_admin_core::test_support::{
        change, fee_coin, setup, sign_as, Fixture, Setup, CREATED_SECONDS,
    };

    use super::*;

    const ONE_HOUR: Duration = Duration::from_secs(60 * 60);
    const CONFIRMED: ChainFacts = ChainFacts {
        confirmations: 1,
        conflict_confirmations: 0,
        block_time: None,
    };
    const DEEP: ChainFacts = ChainFacts {
        confirmations: FINAL_CONFIRMATIONS,
        ..CONFIRMED
    };

    trait DatabaseFixture {
        fn file(&mut self, psbts: Vec<Psbt>) -> BundleFile;
        fn receive(
            &mut self,
            database: &mut LocalDatabase,
            file: BundleFile,
            source: Source,
        ) -> Option<Received>;
        fn valid_report(&self, i: usize) -> Vec<VerifiedReport>;
        fn claim(&self, i: usize) -> OutPoint;
    }

    impl DatabaseFixture for Setup {
        fn file(&mut self, psbts: Vec<Psbt>) -> BundleFile {
            Bundle::create(&self.deployment, self.created_at, psbts, &mut self.chain)
                .unwrap()
                .to_file()
        }

        fn receive(
            &mut self,
            database: &mut LocalDatabase,
            file: BundleFile,
            source: Source,
        ) -> Option<Received> {
            database
                .receive(
                    &self.deployment,
                    file,
                    self.created_at,
                    &mut self.chain,
                    source,
                )
                .unwrap()
        }

        /// The false-claim report check result for the claim of game `i`.
        fn valid_report(&self, i: usize) -> Vec<VerifiedReport> {
            let game = &self.games[i];

            report::verify_reports(
                &self.deployment,
                &[game.report()],
                &game.lookup(),
                &HashMap::new(),
            )
        }

        fn claim(&self, i: usize) -> OutPoint {
            let psbt = build_psbt(
                &self.deployment,
                &[ConnectorRef::new(self.games[i].claim_txid())],
                &[],
                &change(&self.fixture, 330),
            )
            .unwrap();

            block_payouts_tx::analyze(&self.deployment, &psbt)
                .unwrap()
                .connector_inputs()[0]
                .admin_payout_outpoint()
        }
    }

    fn txid(psbt: &Psbt) -> Txid {
        psbt.unsigned_tx.compute_txid()
    }

    fn pending_txids(refresh: &Refresh) -> Vec<Txid> {
        refresh
            .pending
            .iter()
            .flat_map(|bundle| bundle.psbts.iter().map(|psbt| psbt.txid))
            .collect()
    }

    fn past_txids(refresh: &Refresh) -> Vec<Txid> {
        refresh.past.iter().map(|past| past.txid).collect()
    }

    #[test]
    fn an_imported_bundle_is_held_and_goes_to_the_coordinator() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        let received = setup.receive(&mut database, file, Source::File).unwrap();
        assert!(!received.was_known);
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);
        assert_eq!(
            database.unsynced(&setup.deployment)[0].id(),
            received.bundle_id
        );
        assert!(database
            .psbt(&received.bundle_id, &txid(&setup.pair))
            .is_some());

        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert_eq!(refresh.pending.len(), 1);
        assert_eq!(
            pending_txids(&refresh).into_iter().collect::<BTreeSet<_>>(),
            [txid(&setup.pair), txid(&setup.single)].into()
        );
        assert!(refresh.past.is_empty());
        assert_eq!(refresh.hidden, 0);
    }

    #[test]
    fn a_second_import_merges_the_signatures() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone()]);
        setup.receive(&mut database, file, Source::File);
        database.refused_upload(&database.unsynced(&setup.deployment)[0].id());

        let mut signed = setup.pair.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 1);
        let file = setup.file(vec![signed]);
        let received = setup
            .receive(&mut database, file.clone(), Source::File)
            .unwrap();
        assert!(received.was_known);
        assert_eq!(received.added_signatures, 2);
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);
        let held = database
            .psbt(&received.bundle_id, &txid(&setup.pair))
            .unwrap();
        assert_eq!(
            block_payouts_tx::analyze(&setup.deployment, held)
                .unwrap()
                .admins_signed(),
            1
        );

        // The coordinator file is identical to the checked copy already held.
        assert!(setup
            .receive(&mut database, file, Source::Coordinator)
            .is_none());
    }

    #[test]
    fn a_later_timestamp_from_a_file_goes_to_the_coordinator() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone()]);
        let bundle_id = setup
            .receive(&mut database, file.clone(), Source::File)
            .unwrap()
            .bundle_id;
        database.refused_upload(&bundle_id);

        let mut later = file;
        later.created_at = setup.created_at + ONE_HOUR;
        let received = database
            .receive(
                &setup.deployment,
                later,
                setup.created_at + ONE_HOUR,
                &mut setup.chain,
                Source::File,
            )
            .unwrap()
            .unwrap();
        assert_eq!(received.added_signatures, 0);
        assert_eq!(
            database.bundle(&bundle_id).unwrap().created_at(),
            setup.created_at + ONE_HOUR
        );
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);
    }

    #[test]
    fn only_bundles_of_the_loaded_configuration_are_uploaded() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone()]);
        let bundle_id = setup
            .receive(&mut database, file, Source::File)
            .unwrap()
            .bundle_id;
        // The admin loads another signers.toml and signs in at a new coordinator.
        let other = Fixture::new(2, 1).deployment();
        assert!(database.unsynced(&other).is_empty());
        database.mark_all_unsynced(&other);
        assert!(database.unsynced(&other).is_empty());
        // Still queued for its own coordinator: the upload never reached it.
        assert_eq!(database.unsynced(&setup.deployment)[0].id(), bundle_id);

        database.mark_all_unsynced(&setup.deployment);
        assert_eq!(database.unsynced(&setup.deployment)[0].id(), bundle_id);
    }

    #[test]
    fn an_upload_leaves_the_queue_only_when_the_answer_holds_every_signature_sent() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let mut signed = setup.pair.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 0);
        let file = setup.file(vec![signed]);
        setup.receive(&mut database, file, Source::File);
        let sent = database.unsynced(&setup.deployment).remove(0);
        let now = setup.created_at;

        // An answer without the signature that was sent keeps the bundle queued.
        let unsigned = setup.file(vec![setup.pair.clone()]);
        assert!(!database
            .receive_reply(&setup.deployment, &sent, unsigned, now, &mut setup.chain)
            .unwrap());
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);

        // An answer for another bundle keeps it queued as well.
        let other = setup.file(vec![setup.single.clone()]);
        assert!(!database
            .receive_reply(&setup.deployment, &sent, other, now, &mut setup.chain)
            .unwrap());
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);

        // An invalid answer is refused and keeps it queued.
        let mut wrong_network = sent.to_file();
        wrong_network.network = bitcoin::Network::Bitcoin;
        assert!(database
            .receive_reply(
                &setup.deployment,
                &sent,
                wrong_network,
                now,
                &mut setup.chain
            )
            .is_err());
        assert_eq!(database.unsynced(&setup.deployment).len(), 1);

        // An answer with every signature sent clears it.
        let mut more = setup.pair.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut more, 0);
        sign_as(&setup.fixture, &setup.deployment, &mut more, 1);
        let merged = setup.file(vec![more]);
        assert!(database
            .receive_reply(&setup.deployment, &sent, merged, now, &mut setup.chain)
            .unwrap());
        assert!(database.unsynced(&setup.deployment).is_empty());
    }

    #[test]
    fn a_confirmed_transaction_moves_to_past_and_back_after_a_reorganization() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        setup.receive(&mut database, file, Source::File);
        let now = setup.created_at + ONE_HOUR;

        let confirmed: BTreeMap<_, _> = [(txid(&setup.pair), CONFIRMED)].into();
        let refresh = database.refresh(&setup.deployment, now, &confirmed);
        assert_eq!(past_txids(&refresh), vec![txid(&setup.pair)]);
        assert_eq!(pending_txids(&refresh), vec![txid(&setup.single)]);

        let reorganized = database.refresh(&setup.deployment, now, &BTreeMap::new());
        assert!(reorganized.past.is_empty());
        assert_eq!(
            pending_txids(&reorganized)
                .into_iter()
                .collect::<BTreeSet<_>>(),
            [txid(&setup.pair), txid(&setup.single)].into()
        );
    }

    #[test]
    fn a_confirmed_conflict_hides_a_transaction() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        setup.receive(&mut database, file, Source::File);
        let conflict = ChainFacts {
            conflict_confirmations: 1,
            ..ChainFacts::default()
        };

        let refresh = database.refresh(
            &setup.deployment,
            setup.created_at,
            &[(txid(&setup.single), conflict)].into(),
        );
        assert_eq!(pending_txids(&refresh), vec![txid(&setup.pair)]);
        assert!(refresh.past.is_empty());
    }

    #[test]
    fn an_expired_bundle_stays_while_a_transaction_confirms_then_moves_it_to_past() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        setup.receive(&mut database, file, Source::File);
        let expired = setup.created_at + BUNDLE_LIFETIME;
        let facts: BTreeMap<_, _> = [(txid(&setup.pair), CONFIRMED)].into();

        let before = database.refresh(&setup.deployment, expired - ONE_HOUR, &facts);
        assert_eq!(pending_txids(&before), vec![txid(&setup.single)]);
        let bundle_id = before.pending[0].id;

        // Expired with a transaction at 1 confirmation: the unconfirmed one leaves the screens,
        // the bundle stays.
        let refresh = database.refresh(&setup.deployment, expired, &facts);
        assert!(refresh.pending.is_empty());
        assert_eq!(past_txids(&refresh), vec![txid(&setup.pair)]);
        assert!(database.bundle(&bundle_id).is_some());

        // At 6 confirmations the bundle is deleted; the transaction stays in Past and is never
        // checked again.
        let deep: BTreeMap<_, _> = [(txid(&setup.pair), DEEP)].into();
        let refresh = database.refresh(&setup.deployment, expired, &deep);
        assert_eq!(past_txids(&refresh), vec![txid(&setup.pair)]);
        assert!(database.bundle(&bundle_id).is_none());
        assert!(database.unsynced(&setup.deployment).is_empty());
        assert!(database.chain_checks().is_empty());
        assert_eq!(
            past_txids(&database.refresh(&setup.deployment, expired, &BTreeMap::new())),
            vec![txid(&setup.pair)]
        );
    }

    #[test]
    fn a_held_transaction_outside_past_is_checked_on_every_refresh() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        setup.receive(&mut database, file, Source::File);
        assert_eq!(database.chain_checks().len(), 2);

        let deep: BTreeMap<_, _> = [(txid(&setup.pair), DEEP)].into();
        database.refresh(&setup.deployment, setup.created_at, &deep);
        assert_eq!(database.chain_checks().len(), 2);
        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert!(refresh.past.is_empty());
        assert_eq!(pending_txids(&refresh).len(), 2);
    }

    #[test]
    fn a_queued_bundle_is_not_deleted_after_sign_in_until_the_coordinator_has_it() {
        let mut setup = setup();
        let deep: BTreeMap<_, _> = [(txid(&setup.pair), DEEP)].into();
        let file = setup.file(vec![setup.pair.clone()]);

        // An app that never signed in deletes as usual.
        let mut offline = LocalDatabase::default();
        setup.receive(&mut offline, file.clone(), Source::File);
        offline.refresh(&setup.deployment, setup.created_at, &deep);
        assert!(offline.bundles.is_empty());
        assert_eq!(offline.past.len(), 1);

        // Signed in: the queued bundle stays although it ended.
        let mut online = LocalDatabase::default();
        let bundle_id = setup
            .receive(&mut online, file.clone(), Source::File)
            .unwrap()
            .bundle_id;
        online.mark_all_unsynced(&setup.deployment);
        let refresh = online.refresh(&setup.deployment, setup.created_at, &deep);
        assert!(online.bundle(&bundle_id).is_some());
        assert!(online.past.is_empty());
        assert_eq!(past_txids(&refresh), vec![txid(&setup.pair)]);
        assert_eq!(online.unsynced(&setup.deployment)[0].id(), bundle_id);

        // The coordinator acknowledges it: the next refresh deletes it.
        let sent = online.unsynced(&setup.deployment).remove(0);
        assert!(online
            .receive_reply(
                &setup.deployment,
                &sent,
                file,
                setup.created_at,
                &mut setup.chain
            )
            .unwrap());
        online.refresh(&setup.deployment, setup.created_at, &deep);
        assert!(online.bundle(&bundle_id).is_none());
        assert_eq!(
            online.past.keys().copied().collect::<Vec<_>>(),
            vec![txid(&setup.pair)]
        );
    }

    #[test]
    fn a_sign_in_with_another_signers_toml_keeps_the_upload_queue() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone()]);
        let bundle_id = setup
            .receive(&mut database, file, Source::File)
            .unwrap()
            .bundle_id;
        database.mark_all_unsynced(&setup.deployment);
        let other = Fixture::new(2, 2).deployment();
        database.mark_all_unsynced(&other);
        assert!(database.unsynced(&other).is_empty());

        // Back to the first deployment: the unacknowledged bundle was not deleted, although it
        // ended, and is still queued.
        database.refresh(
            &setup.deployment,
            setup.created_at,
            &[(txid(&setup.pair), DEEP)].into(),
        );
        assert!(database.bundle(&bundle_id).is_some());
        assert_eq!(database.unsynced(&setup.deployment)[0].id(), bundle_id);
    }

    #[test]
    fn a_returning_bundle_is_held_until_refresh_and_its_transaction_stays_in_past() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone()]);
        setup.receive(&mut database, file.clone(), Source::File);
        database.refresh(
            &setup.deployment,
            setup.created_at,
            &[(txid(&setup.pair), DEEP)].into(),
        );
        assert!(database.bundles.is_empty());

        let entry = database.past[&txid(&setup.pair)];
        let received = setup
            .receive(&mut database, file, Source::Coordinator)
            .unwrap();
        assert!(database.bundle(&received.bundle_id).is_some());
        assert!(database.chain_checks().is_empty());

        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert!(database.bundles.is_empty());
        assert_eq!(database.past[&entry.txid], entry);
        assert_eq!(past_txids(&refresh), [entry.txid]);
        assert!(refresh.pending.is_empty());
    }

    #[test]
    fn a_bundle_with_some_transactions_in_past_is_taken_in() {
        let block_time = UNIX_EPOCH + Duration::from_secs(CREATED_SECONDS);
        let deep = ChainFacts {
            block_time: Some(block_time),
            ..DEEP
        };
        for source in [Source::File, Source::Coordinator] {
            let mut setup = setup();
            let mut database = LocalDatabase::default();
            let pair = txid(&setup.pair);
            let single = txid(&setup.single);
            let first = setup.file(vec![setup.pair.clone()]);
            setup.receive(&mut database, first, Source::File);
            database.refresh(&setup.deployment, setup.created_at, &[(pair, deep)].into());
            assert_eq!(database.past.keys().copied().collect::<Vec<_>>(), [pair]);

            let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
            assert!(!database.holds_file(&file));
            let bundle_id = setup
                .receive(&mut database, file, source)
                .unwrap()
                .bundle_id;
            assert!(database.bundle(&bundle_id).is_some());
            assert_eq!(database.past[&pair].block_time, Some(block_time));
            assert_eq!(
                database
                    .chain_checks()
                    .iter()
                    .map(|check| check.txid)
                    .collect::<Vec<_>>(),
                [single]
            );
            let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
            assert_eq!(
                refresh.past,
                vec![PastTransaction {
                    txid: pair,
                    block_time: Some(block_time),
                }]
            );
            assert_eq!(refresh.pending[0].psbts[0].txid, single);

            // B reaches 6 confirmations: the bundle ends, both are in the stored Past list. An
            // imported bundle waits for the coordinator while signed in; this app never signed in.
            database.refresh(
                &setup.deployment,
                setup.created_at,
                &[(single, DEEP)].into(),
            );
            assert!(database.bundles.is_empty());
            assert_eq!(database.past[&pair].block_time, Some(block_time));
            assert!(database.past.contains_key(&single));
        }
    }

    #[test]
    fn coordinator_past_entries_are_rechecked_until_six_deep_locally() {
        let setup = setup();
        let mut database = LocalDatabase::default();
        let block_time = UNIX_EPOCH + Duration::from_secs(CREATED_SECONDS);
        let known = [9_u8, 8, 7].map(|byte| Txid::from_byte_array([byte; 32]));
        let entries: Vec<PastEntry> = known
            .into_iter()
            .map(|txid| PastEntry {
                txid,
                block_time: Some(block_time),
            })
            .collect();
        assert_eq!(database.past_to_check(&entries), known.to_vec());

        // An entry that is 6 deep goes to Past with this app's block time; one with fewer
        // confirmations is checked again on the next sync.
        let own_time = block_time + ONE_HOUR;
        database.take_past(
            &[
                (
                    known[0],
                    ChainFacts {
                        block_time: Some(own_time),
                        ..DEEP
                    },
                ),
                (known[1], CONFIRMED),
            ]
            .into(),
        );
        assert_eq!(database.past_to_check(&entries), vec![known[1], known[2]]);
        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert_eq!(
            refresh.past,
            vec![PastTransaction {
                txid: known[0],
                block_time: Some(own_time),
            }]
        );
        database.take_past(&[(known[1], DEEP)].into());
        assert_eq!(database.past_to_check(&entries), vec![known[2]]);
        assert!(database.past.contains_key(&known[1]));
    }

    #[test]
    fn coordinator_files_are_checked_again_unless_they_equal_the_local_bundle() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let unsigned = setup.file(vec![setup.pair.clone()]);
        let mut signed = setup.pair.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 0);
        let signed = setup.file(vec![signed]);

        let mut wrong_network = signed.clone();
        wrong_network.network = bitcoin::Network::Testnet;

        for _ in 0..2 {
            assert!(database
                .receive(
                    &setup.deployment,
                    wrong_network.clone(),
                    setup.created_at,
                    &mut setup.chain,
                    Source::Coordinator
                )
                .is_err());
            assert!(database.bundles.is_empty());
        }

        let id = setup
            .receive(&mut database, unsigned.clone(), Source::Coordinator)
            .unwrap()
            .bundle_id;
        setup
            .receive(&mut database, signed.clone(), Source::Coordinator)
            .unwrap();
        assert_eq!(database.bundle(&id).unwrap().to_file(), signed);
        assert!(database.unsynced.is_empty());

        setup.chain.clear();
        // An identical copy succeeds without inputs. A previously accepted, older copy must
        // pass the input check again, even though its transaction ID is the same.
        assert!(setup
            .receive(&mut database, signed.clone(), Source::Coordinator)
            .is_none());
        assert!(matches!(
            database.receive(
                &setup.deployment,
                unsigned,
                setup.created_at,
                &mut setup.chain,
                Source::Coordinator
            ),
            Err(BundleError::UnknownInput { .. })
        ));
        assert_eq!(database.bundle(&id).unwrap().to_file(), signed);
    }

    #[test]
    fn signing_is_refused_until_reports_cover_every_claim_input() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let file = setup.file(vec![setup.pair.clone(), setup.single.clone()]);
        let bundle_id = setup
            .receive(&mut database, file, Source::File)
            .unwrap()
            .bundle_id;
        let now = setup.created_at;
        let pair = txid(&setup.pair);
        // Whether the PSBT is verified, and for each claim input whether it is covered.
        let verified = |database: &mut LocalDatabase| {
            let psbt = database
                .refresh(&setup.deployment, now, &BTreeMap::new())
                .pending[0]
                .psbts
                .iter()
                .find(|psbt| psbt.txid == pair)
                .unwrap()
                .clone();

            (psbt.verified, psbt.claims_verified)
        };

        assert!(database
            .signable(&setup.deployment, &bundle_id, &pair, now)
            .is_err());
        assert_eq!(verified(&mut database), (false, vec![false, false]));

        assert_eq!(
            database.record_reports(&setup.valid_report(0)),
            vec![setup.claim(0)]
        );
        assert!(database
            .signable(&setup.deployment, &bundle_id, &pair, now)
            .is_err());
        assert_eq!(verified(&mut database), (false, vec![true, false]));

        database.record_reports(&setup.valid_report(1));
        let (psbt, _, reports) = database
            .signable(&setup.deployment, &bundle_id, &pair, now)
            .unwrap();
        assert_eq!(txid(&psbt), pair);
        // The false-claim reports that verified it come along for the check before the Ledger.
        assert_eq!(
            reports,
            vec![setup.games[0].report(), setup.games[1].report()]
        );
        assert_eq!(verified(&mut database), (true, vec![true, true]));
        assert!(database
            .signable(&setup.deployment, &bundle_id, &txid(&setup.single), now)
            .is_err());

        // An expired bundle is never signed.
        assert!(database
            .signable(&setup.deployment, &bundle_id, &pair, now + BUNDLE_LIFETIME)
            .is_err());
    }

    #[test]
    fn leftover_claims_are_the_ones_in_no_held_bundle() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let claims = [setup.claim(0), setup.claim(1), setup.claim(2)];
        assert_eq!(
            database.leftover_claims(&setup.deployment, setup.created_at, claims),
            {
                let mut sorted = claims.to_vec();
                sorted.sort();
                sorted
            }
        );

        let file = setup.file(vec![setup.pair.clone()]);
        setup.receive(&mut database, file, Source::File);
        assert_eq!(
            database.leftover_claims(&setup.deployment, setup.created_at, claims),
            vec![setup.claim(2)]
        );

        // Claims of a PSBT hidden by a confirmed conflicting spend (here: its fee coin) are
        // leftovers again.
        let conflict = ChainFacts {
            conflict_confirmations: 1,
            ..ChainFacts::default()
        };
        database.refresh(
            &setup.deployment,
            setup.created_at,
            &[(txid(&setup.pair), conflict)].into(),
        );
        assert_eq!(
            database
                .leftover_claims(&setup.deployment, setup.created_at, claims)
                .len(),
            3
        );
        database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert_eq!(
            database.leftover_claims(&setup.deployment, setup.created_at, claims),
            vec![setup.claim(2)]
        );

        // Claims of an expired bundle are leftovers again.
        assert_eq!(
            database
                .leftover_claims(
                    &setup.deployment,
                    setup.created_at + BUNDLE_LIFETIME,
                    claims
                )
                .len(),
            3
        );
    }

    #[test]
    fn row_actions_use_the_copy_of_the_named_bundle() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let alone = setup.file(vec![setup.pair.clone()]);
        let alone = setup
            .receive(&mut database, alone, Source::File)
            .unwrap()
            .bundle_id;
        // The same transaction, fully signed, in another bundle.
        let mut signed = setup.pair.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 0);
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 1);
        payout_admin_core::test_support::sign_fee(
            &setup.fixture,
            &mut signed,
            &fee_coin(&setup.fixture, 0, 0, 50_000),
            0,
        );
        let together = setup.file(vec![signed, setup.single.clone()]);
        let together = setup
            .receive(&mut database, together, Source::File)
            .unwrap()
            .bundle_id;
        let pair = txid(&setup.pair);
        let complete = |psbt: &Psbt| {
            block_payouts_tx::analyze(&setup.deployment, psbt)
                .unwrap()
                .is_complete()
        };
        assert!(!complete(database.psbt(&alone, &pair).unwrap()));
        assert!(complete(database.psbt(&together, &pair).unwrap()));

        // The broadcast takes the copy that is fully signed.
        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        let due = database.broadcast_due(&refresh);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0, pair);
        assert!(complete(&due[0].1));

        // Signatures pasted into one bundle stay in that bundle.
        let text = block_payouts_tx::signatures_text(
            &block_payouts_tx::export_signatures(
                &setup.deployment,
                database.psbt(&together, &pair).unwrap(),
            )
            .unwrap(),
        );
        let outcome = database
            .paste_signatures(&setup.deployment, &alone, &pair, &text)
            .unwrap();
        assert!(!outcome.added().is_empty());
        assert_eq!(
            block_payouts_tx::analyze(&setup.deployment, database.psbt(&alone, &pair).unwrap())
                .unwrap()
                .admins_signed(),
            2
        );
    }

    #[test]
    fn a_fully_signed_transaction_is_broadcast_once() {
        let mut setup = setup();
        let mut database = LocalDatabase::default();
        let mut signed = setup.single.clone();
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 1);
        sign_as(&setup.fixture, &setup.deployment, &mut signed, 2);
        payout_admin_core::test_support::sign_fee(
            &setup.fixture,
            &mut signed,
            &fee_coin(&setup.fixture, 0, 1, 50_000),
            1,
        );
        let file = setup.file(vec![setup.pair.clone(), signed]);
        setup.receive(&mut database, file, Source::File);
        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        let due: Vec<_> = database
            .broadcast_due(&refresh)
            .into_iter()
            .map(|(txid, _)| txid)
            .collect();
        assert_eq!(due, vec![txid(&setup.single)]);

        database.record_broadcast(txid(&setup.single), Err("mempool full".into()));
        let refresh = database.refresh(&setup.deployment, setup.created_at, &BTreeMap::new());
        assert!(database.broadcast_due(&refresh).is_empty());
        let single = refresh.pending[0]
            .psbts
            .iter()
            .find(|psbt| psbt.txid == txid(&setup.single))
            .unwrap();
        assert_eq!(single.broadcast, Some(Some("mempool full".into())));
    }
}

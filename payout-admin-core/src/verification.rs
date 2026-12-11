//! The claims that this app has seen covered by checked false-claim reports since it started, with
//! the false-claim report that covers each one. The reports stay in memory only: they are never
//! stored and never synced. Right before the Ledger prompt the app checks them against Electrum
//! again ([`VerifiedClaims::reports_for`]).
//!
//! Invariants:
//!
//! - If a PSBT is verified, then this app has checked, since it started, false-claim reports that
//!   cover every claim input of the PSBT.
//! - If "verified" is set, then this app set it: [`VerifiedClaims`] has no `Deserialize`, and its
//!   only way to grow is [`VerifiedClaims::record`], which takes the results of
//!   [`crate::report::verify_reports`]. A bundle file and the coordinator never carry it.

use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};

use bitcoin::OutPoint;

use crate::block_payouts_tx::Analysis;
use crate::report::{Report, ReportVerdict, VerifiedReport};

/// The admin payout connectors (claim outpoints) covered by valid false-claim reports that this
/// app checked against its own Electrum server, each with the single-contest false-claim report
/// that covers it. Lives in memory while the app runs.
#[derive(Debug, Clone, Default)]
pub struct VerifiedClaims {
    claims: BTreeMap<OutPoint, Report>,
}

impl VerifiedClaims {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the claims of the reports that [`crate::report::verify_reports`] found valid, each
    /// with its report; a later valid report of a claim replaces the earlier one. Invalid and spent
    /// ones are not recorded. Returns the claims that were not covered before, ascending.
    pub fn record(&mut self, verified_reports: &[VerifiedReport]) -> Vec<OutPoint> {
        let mut newly_covered = BTreeSet::new();
        for verified_report in verified_reports {
            if verified_report.verdict() != &ReportVerdict::Valid {
                continue;
            }

            if let Some(claim) = verified_report.new_claim_admin_payout_outpoint() {
                let report = verified_report.report().clone();
                match self.claims.entry(claim) {
                    Entry::Vacant(entry) => {
                        entry.insert(report);
                        newly_covered.insert(claim);
                    }
                    Entry::Occupied(mut entry) => {
                        entry.insert(report);
                    }
                }
            }
        }

        newly_covered.into_iter().collect()
    }

    /// Whether a checked false-claim report covers this claim's admin payout connector.
    pub fn covers(&self, claim: &OutPoint) -> bool {
        self.claims.contains_key(claim)
    }

    /// Whether the PSBT is verified: it has claim inputs and checked false-claim reports cover
    /// every one of them.
    pub fn is_verified(&self, analysis: &Analysis) -> bool {
        let claims = analysis.connector_inputs();

        !claims.is_empty()
            && claims
                .iter()
                .all(|input| self.covers(&input.admin_payout_outpoint()))
    }

    /// The false-claim reports that cover the claim inputs of the PSBT, one per claim input in
    /// input order, for the check against Electrum right before the Ledger prompt. `None` unless
    /// the PSBT is verified ([`Self::is_verified`]).
    pub fn reports_for(&self, analysis: &Analysis) -> Option<Vec<Report>> {
        if !self.is_verified(analysis) {
            return None;
        }

        analysis
            .connector_inputs()
            .iter()
            .map(|input| self.claims.get(&input.admin_payout_outpoint()).cloned())
            .collect()
    }

    /// Every covered claim, ascending.
    pub fn claims(&self) -> impl Iterator<Item = OutPoint> + '_ {
        self.claims.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::block_payouts_tx::{analyze, build_psbt, ConnectorRef};
    use crate::report;
    use crate::report::ConnectorState;
    use crate::test_support::*;

    #[test]
    fn only_valid_reports_cover_claims_and_every_claim_input_must_be_covered() {
        let fixture = Fixture::new(3, 2);
        let deployment = fixture.deployment();
        let reported = fixture.game(&deployment, 0);
        let unreported = fixture.game(&deployment, 1);
        let psbt = build_psbt(
            &deployment,
            &[
                ConnectorRef::new(reported.claim_txid()),
                ConnectorRef::new(unreported.claim_txid()),
            ],
            &[],
            &change(&fixture, 330),
        )
        .unwrap();
        let analysis = analyze(&deployment, &psbt).unwrap();
        let reported_claim = analysis.connector_inputs()[0].admin_payout_outpoint();
        let mut verified = VerifiedClaims::new();
        assert!(!verified.is_verified(&analysis));

        let spent: HashMap<_, _> = [(reported_claim, ConnectorState::SpentConfirmed)].into();
        let spent_reports = report::verify_reports(
            &deployment,
            &[reported.report()],
            &reported.lookup(),
            &spent,
        );
        assert!(verified.record(&spent_reports).is_empty());

        let mut missing_transactions = reported.lookup();
        missing_transactions.remove(&reported.claim_txid());
        let invalid_reports = report::verify_reports(
            &deployment,
            &[reported.report()],
            &missing_transactions,
            &HashMap::new(),
        );
        assert!(verified.record(&invalid_reports).is_empty());

        let valid_reports = report::verify_reports(
            &deployment,
            &[reported.report()],
            &reported.lookup(),
            &HashMap::new(),
        );
        assert_eq!(verified.record(&valid_reports), vec![reported_claim]);
        assert!(verified.record(&valid_reports).is_empty());
        assert!(verified.covers(&reported_claim));
        assert!(!verified.is_verified(&analysis));
        assert_eq!(verified.reports_for(&analysis), None);

        let other_reports = report::verify_reports(
            &deployment,
            &[unreported.report()],
            &unreported.lookup(),
            &HashMap::new(),
        );
        verified.record(&other_reports);
        assert!(verified.is_verified(&analysis));
        // The reports that verified the PSBT stay for the check right before the Ledger prompt.
        assert_eq!(
            verified.reports_for(&analysis),
            Some(vec![reported.report(), unreported.report()])
        );
    }
}

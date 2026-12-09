//! In-memory proposal repository for POC and testing.

use crate::application::proposals::{
    broadcast_claim_allowed, broadcast_write_for_report, decide_additional_pair,
    exceeds_pair_limit, reports_tracked_pair, row_still_has_reveal, AdditionalPair,
    BroadcastClaimFacts, AUTHORITY_IN_FLIGHT, DROPPED_BUNDLE, PAIR_LIMIT_REACHED,
};
use crate::application::traits::ProposalRepository;
use crate::domain::authority::Authority;
use crate::domain::proposal::{
    ActionId, BroadcastAttempt, BroadcastStatus, Proposal, ProposalSignature, ProposalStatus,
};
use crate::error::AppError;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::RwLock;

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct InMemoryProposalRepository {
    proposals: RwLock<HashMap<ActionId, Proposal>>,
}

impl InMemoryProposalRepository {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new() -> Self {
        Self {
            proposals: RwLock::new(HashMap::new()),
        }
    }

    /// Put a row into a broadcast state and set its claim time. Tests only: no
    /// port writes the claim timestamp directly.
    #[cfg(test)]
    pub(crate) fn stage_broadcast_claim(
        &self,
        action_id: &ActionId,
        status: BroadcastStatus,
        commit_txid: Option<&str>,
        reveal_txid: Option<&str>,
        claimed_at: Option<chrono::DateTime<Utc>>,
        broadcast_error: Option<&str>,
    ) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Err(AppError::NotFound);
        };
        proposal.broadcast_status = status;
        proposal.commit_txid = commit_txid.map(str::to_string);
        proposal.reveal_txid = reveal_txid.map(str::to_string);
        proposal.broadcast_error = broadcast_error.map(str::to_string);
        proposal.broadcast_claimed_at = claimed_at;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn broadcast_claimed_at(
        &self,
        action_id: &ActionId,
    ) -> Option<chrono::DateTime<Utc>> {
        self.proposals
            .read()
            .ok()
            .and_then(|proposals| proposals.get(action_id)?.broadcast_claimed_at)
    }
}

fn apply_broadcast_status(
    proposal: &mut Proposal,
    status: BroadcastStatus,
    proposal_status: Option<ProposalStatus>,
    commit_txid: Option<&str>,
    reveal_txid: Option<&str>,
    error: Option<&str>,
) {
    proposal.broadcast_status = status;
    proposal.updated_at = Utc::now();
    if let Some(s) = proposal_status {
        proposal.status = s;
    }
    if let Some(txid) = commit_txid {
        proposal.commit_txid = Some(txid.to_string());
    }
    if let Some(txid) = reveal_txid {
        proposal.reveal_txid = Some(txid.to_string());
    }
    proposal.broadcast_error = error.map(|s| s.to_string());
}

#[async_trait::async_trait]
impl ProposalRepository for InMemoryProposalRepository {
    async fn save_proposal(&self, proposal: Proposal) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        if proposals.contains_key(&proposal.action_id) {
            return Err(AppError::Conflict("proposal already exists".to_string()));
        }
        proposals.insert(proposal.action_id.clone(), proposal);
        Ok(())
    }

    async fn find_by_action_id(&self, action_id: &ActionId) -> Result<Option<Proposal>, AppError> {
        let proposals = self
            .proposals
            .read()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        Ok(proposals.get(action_id).cloned())
    }

    async fn add_signature(
        &self,
        action_id: &ActionId,
        signer_pubkey: &str,
        signature_hex: &str,
    ) -> Result<Option<Proposal>, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Ok(None);
        };
        let already_signed = proposal
            .signatures
            .iter()
            .any(|s| s.signer_pubkey.eq_ignore_ascii_case(signer_pubkey));
        if already_signed {
            return Err(AppError::Conflict("signer already signed".to_string()));
        }
        proposal.signatures.push(ProposalSignature {
            signer_pubkey: signer_pubkey.to_string(),
            signature_hex: signature_hex.to_string(),
        });
        Ok(Some(proposal.clone()))
    }

    async fn list_by_status(
        &self,
        authority: Authority,
        status: Option<ProposalStatus>,
    ) -> Result<Vec<Proposal>, AppError> {
        let proposals = self
            .proposals
            .read()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        Ok(proposals
            .values()
            .filter(|p| p.authority == authority && status.is_none_or(|s| p.status == s))
            .cloned()
            .collect())
    }

    async fn claim_broadcast(&self, action_id: &ActionId) -> Result<Proposal, AppError> {
        // The write lock serializes claims in this process.
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(own) = proposals.get(action_id).cloned() else {
            return Err(AppError::NotFound);
        };
        let now = Utc::now();
        let own_facts = BroadcastClaimFacts::from(&own);
        let others: Vec<BroadcastClaimFacts> = proposals
            .values()
            .filter(|proposal| {
                proposal.action_id != own.action_id && proposal.authority == own.authority
            })
            .map(BroadcastClaimFacts::from)
            .collect();
        if !broadcast_claim_allowed(&own_facts, &others, now) {
            return Err(AppError::Conflict(AUTHORITY_IN_FLIGHT.to_string()));
        }
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Err(AppError::Internal(anyhow::anyhow!(
                "claim row disappeared while the lock was held"
            )));
        };
        proposal.broadcast_status = BroadcastStatus::CommitBroadcasted;
        proposal.broadcast_error = None;
        proposal.commit_txid = None;
        proposal.reveal_txid = None;
        proposal.updated_at = now;
        proposal.broadcast_claimed_at = Some(now);
        Ok(proposal.clone())
    }

    async fn release_broadcast_if_unchanged(
        &self,
        observed: &Proposal,
    ) -> Result<Option<Proposal>, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(current) = proposals.get_mut(&observed.action_id) else {
            return Ok(None);
        };

        if current.status == ProposalStatus::Approved
            && current.broadcast_status == observed.broadcast_status
            && current.commit_txid == observed.commit_txid
            && current.reveal_txid == observed.reveal_txid
            && current.broadcast_claimed_at == observed.broadcast_claimed_at
            && current.updated_at == observed.updated_at
        {
            apply_broadcast_status(
                current,
                BroadcastStatus::Failed,
                None,
                None,
                None,
                Some(DROPPED_BUNDLE),
            );
        }

        Ok(Some(current.clone()))
    }

    async fn register_additional_pair(
        &self,
        action_id: &ActionId,
        attempt: BroadcastAttempt,
        abandoned: &[String],
    ) -> Result<Proposal, AppError> {
        // The write lock serializes registrations in this process.
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Err(AppError::NotFound);
        };
        match decide_additional_pair(proposal, &attempt, abandoned) {
            Err(refusal) => return Err(AppError::Conflict(refusal.to_string())),
            Ok(AdditionalPair::AlreadyRegistered) => return Ok(proposal.clone()),
            Ok(AdditionalPair::Register) => {}
        }
        let now = Utc::now();
        proposal.broadcast_status = BroadcastStatus::CommitBroadcasted;
        proposal.commit_txid = Some(attempt.commit_txid.clone());
        proposal.reveal_txid = Some(attempt.reveal_txid.clone());
        proposal.broadcast_error = None;
        proposal.broadcast_claimed_at = Some(now);
        proposal.updated_at = now;
        proposal.broadcast_attempts.push(attempt);
        Ok(proposal.clone())
    }

    async fn set_status_if_pending(
        &self,
        action_id: &ActionId,
        status: ProposalStatus,
    ) -> Result<Option<Proposal>, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(row) = proposals.get_mut(action_id) else {
            return Ok(None);
        };

        if row.status == ProposalStatus::Pending {
            row.status = status;
            row.updated_at = Utc::now();
        }

        Ok(Some(row.clone()))
    }

    #[cfg(test)]
    async fn update_broadcast_status(
        &self,
        action_id: &ActionId,
        status: BroadcastStatus,
        proposal_status: Option<ProposalStatus>,
        commit_txid: Option<&str>,
        reveal_txid: Option<&str>,
        error: Option<&str>,
    ) -> Result<Option<Proposal>, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Ok(None);
        };
        apply_broadcast_status(
            proposal,
            status,
            proposal_status,
            commit_txid,
            reveal_txid,
            error,
        );
        Ok(Some(proposal.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn update_reported_pair_status(
        &self,
        action_id: &ActionId,
        status: BroadcastStatus,
        proposal_status: Option<ProposalStatus>,
        commit_txid: Option<&str>,
        reveal_txid: Option<&str>,
        error: Option<&str>,
        attempt: Option<BroadcastAttempt>,
        live: &[String],
    ) -> Result<Option<Proposal>, AppError> {
        // Checked and written under one write lock, like the registration it must not overwrite.
        // The pair is listed only when this same write applies, so a report that lost the race
        // cannot leave a foreign reveal for the reconcile to confirm (#605).
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Ok(None);
        };
        if proposal.status == ProposalStatus::Approved
            && (proposal_status != Some(ProposalStatus::Enacted)
                || proposal.broadcast_status == BroadcastStatus::RevealConfirmed)
            && (status != BroadcastStatus::RevealConfirmed || proposal.broadcast_status == status)
            && reports_tracked_pair(reveal_txid, proposal.reveal_txid.as_deref())
        {
            if attempt
                .as_ref()
                .is_some_and(|attempt| exceeds_pair_limit(proposal, attempt))
            {
                return Err(AppError::Conflict(PAIR_LIMIT_REACHED.to_string()));
            }
            if let Some(attempt) = attempt {
                let kept = proposal
                    .broadcast_attempts
                    .iter()
                    .any(|kept| kept.reveal_txid.eq_ignore_ascii_case(&attempt.reveal_txid));
                if !kept {
                    proposal.broadcast_attempts.push(attempt);
                }
            }
            // After the attempt is listed, so a failed second pair puts the row back on an
            // earlier one the node still has (#605).
            let write =
                broadcast_write_for_report(proposal, status, commit_txid, reveal_txid, error, live);
            apply_broadcast_status(
                proposal,
                write.status,
                proposal_status,
                write.commit_txid.as_deref(),
                write.reveal_txid.as_deref(),
                write.error.as_deref(),
            );
        }
        Ok(Some(proposal.clone()))
    }

    async fn confirm_tracked_reveal(
        &self,
        action_id: &ActionId,
        observed_reveal: Option<&str>,
        commit_txid: &str,
        reveal_txid: &str,
    ) -> Result<Option<Proposal>, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        let Some(proposal) = proposals.get_mut(action_id) else {
            return Ok(None);
        };
        let confirmable = matches!(
            proposal.broadcast_status,
            BroadcastStatus::CommitBroadcasted
                | BroadcastStatus::CommitConfirmed
                | BroadcastStatus::RevealBroadcasted
                | BroadcastStatus::Failed
        );
        if proposal.status != ProposalStatus::Approved
            || !confirmable
            || !row_still_has_reveal(observed_reveal, proposal.reveal_txid.as_deref())
        {
            return Ok(None);
        }
        proposal.broadcast_status = BroadcastStatus::RevealConfirmed;
        proposal.commit_txid = Some(commit_txid.to_ascii_lowercase());
        proposal.reveal_txid = Some(reveal_txid.to_ascii_lowercase());
        proposal.broadcast_error = None;
        proposal.updated_at = Utc::now();
        Ok(Some(proposal.clone()))
    }

    async fn find_cancel_for_target(
        &self,
        target: &ActionId,
    ) -> Result<Option<Proposal>, AppError> {
        let proposals = self
            .proposals
            .read()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        Ok(proposals
            .values()
            .find(|p| p.target_action_id.as_ref() == Some(target))
            .cloned())
    }

    async fn update_activation_height(
        &self,
        action_id: &ActionId,
        height: u64,
    ) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        if let Some(proposal) = proposals.get_mut(action_id) {
            proposal.activation_height = Some(height);
            proposal.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn update_update_id_in_queue(
        &self,
        action_id: &ActionId,
        update_id: u32,
    ) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;
        if let Some(proposal) = proposals.get_mut(action_id) {
            proposal.update_id_in_queue = Some(update_id);
            proposal.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn record_queue_entry(
        &self,
        action_id: &ActionId,
        id: u32,
        height: u32,
    ) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;

        if let Some(row) = proposals.get_mut(action_id).filter(|row| {
            matches!(
                row.status,
                ProposalStatus::Pending | ProposalStatus::Approved
            )
        }) {
            if row.broadcast_status != BroadcastStatus::RevealConfirmed {
                row.commit_txid = None;
                row.reveal_txid = None;
            }

            row.status = ProposalStatus::Approved;
            row.broadcast_status = BroadcastStatus::RevealConfirmed;
            row.broadcast_error = None;
            row.update_id_in_queue = Some(id);
            row.activation_height = Some(u64::from(height));
            row.updated_at = Utc::now();
        }

        Ok(())
    }

    async fn finish_proposal(
        &self,
        action_id: &ActionId,
        status: ProposalStatus,
    ) -> Result<(), AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;

        if let Some(row) = proposals.get_mut(action_id).filter(|row| {
            matches!(
                row.status,
                ProposalStatus::Pending | ProposalStatus::Approved
            )
        }) {
            row.status = status;
            row.updated_at = Utc::now();

            for cancel in proposals.values_mut().filter(|cancel| {
                cancel.target_action_id.as_ref() == Some(action_id)
                    && matches!(
                        cancel.status,
                        ProposalStatus::Pending | ProposalStatus::Approved
                    )
            }) {
                cancel.status = ProposalStatus::Expired;
                cancel.updated_at = Utc::now();
            }
        }

        Ok(())
    }

    async fn enact_cancel(
        &self,
        cancel_action_id: &ActionId,
        target_action_id: &ActionId,
    ) -> Result<bool, AppError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|_| AppError::Internal(anyhow::anyhow!("repo lock poisoned")))?;

        let target_is_approved = proposals
            .get(target_action_id)
            .map(|p| p.status == ProposalStatus::Approved)
            .unwrap_or(false);

        if !target_is_approved {
            return Ok(false);
        }

        if let Some(target) = proposals.get_mut(target_action_id) {
            target.status = ProposalStatus::Canceled;
            target.updated_at = Utc::now();
        }
        if let Some(proposal) = proposals.get_mut(cancel_action_id) {
            proposal.status = ProposalStatus::Enacted;
            proposal.updated_at = Utc::now();
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::authority::Authority;
    use crate::domain::proposal::{
        ActionId, BroadcastStatus, Proposal, ProposalSignature, ProposalStatus,
    };
    use chrono::Utc;

    fn make_proposal(action_id: &str, signer_pubkey: &str) -> Proposal {
        Proposal {
            action_id: ActionId(action_id.to_string()),
            seq_no: 1,
            authority: Authority::StrataAdmin,
            status: ProposalStatus::Pending,
            required_signatures: 2,
            action_hex: "deadbeef".to_string(),
            title: None,
            signatures: vec![ProposalSignature {
                signer_pubkey: signer_pubkey.to_string(),
                signature_hex: "sig0".to_string(),
            }],
            broadcast_status: BroadcastStatus::Idle,
            commit_txid: None,
            reveal_txid: None,
            broadcast_error: None,
            target_action_id: None,
            activation_height: None,
            update_id_in_queue: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            broadcast_claimed_at: None,
            broadcast_attempts: Vec::new(),
        }
    }

    /// `updated_at` is what the screens read to say how long a bundle has been sitting where it
    /// is, and the Postgres repository bumps it on every write that changes a proposal. This one
    /// used to bump on the broadcast writes only, so the two disagreed and nothing noticed:
    /// the suite runs against this repository.
    #[tokio::test]
    async fn every_write_moves_updated_at() {
        let repo = InMemoryProposalRepository::new();
        let action_id = ActionId("action1".to_string());
        let mut proposal = make_proposal("action1", "02aa");
        proposal.updated_at = Utc::now() - chrono::Duration::hours(1);
        let before = proposal.updated_at;
        repo.save_proposal(proposal).await.unwrap();

        repo.update_activation_height(&action_id, 101)
            .await
            .unwrap();
        let after_height = repo.find_by_action_id(&action_id).await.unwrap().unwrap();
        assert!(
            after_height.updated_at > before,
            "activation height is a change"
        );

        repo.update_update_id_in_queue(&action_id, 7).await.unwrap();
        let after_queue = repo.find_by_action_id(&action_id).await.unwrap().unwrap();
        assert!(
            after_queue.updated_at >= after_height.updated_at,
            "the queue id is a change too"
        );
    }

    #[tokio::test]
    async fn test_add_signature_rejects_duplicate_signer_under_write_lock() {
        let repo = InMemoryProposalRepository::new();
        let pubkey = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let proposal = make_proposal("action1", pubkey);
        repo.save_proposal(proposal).await.unwrap();

        // first add should fail — signer already in initial signatures
        let result = repo
            .add_signature(&ActionId("action1".to_string()), pubkey, "sig_dup")
            .await;
        assert!(matches!(result.unwrap_err(), AppError::Conflict(_)));
    }
}

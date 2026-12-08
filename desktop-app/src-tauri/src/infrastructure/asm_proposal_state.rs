use serde::Serialize;
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_proto_administration::{AdministrationSubprotoState, QueuedUpdate};
use strata_asm_txs_admin::actions::{MultisigAction, UpdateId};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalState {
    Open,
    TooEarly,
    StaleSignatures,
    Queued { update_id: UpdateId },
    SequenceNumberUsed,
    TargetNotQueued,
    Unknown,
}

pub struct SigningRoleState<'a> {
    pub last_seqno: u64,
    max_gap: u8,
    pub threshold: u8,
    signers: &'a [P2wpkhAddress],
    queue: &'a [QueuedUpdate],
}

impl<'a> SigningRoleState<'a> {
    pub fn for_action(
        admin: &'a AdministrationSubprotoState,
        action: &MultisigAction,
    ) -> Option<Self> {
        let authority = admin.authority(action.required_role())?;

        Some(Self {
            last_seqno: authority.last_seqno(),
            max_gap: admin.max_seqno_gap().get(),
            threshold: authority.config().threshold(),
            signers: authority.config().signers(),
            queue: admin.queued(),
        })
    }

    pub fn missing_cancel_target(&self, action: &MultisigAction) -> bool {
        matches!(action, MultisigAction::Cancel(cancel) if !self.queue.iter().any(|entry|
            entry.id() == cancel.target_id() && entry.action() == cancel.update()))
    }
}

pub fn proposal_state(
    action: &MultisigAction,
    seq_no: u64,
    collected: &[P2wpkhAddress],
    stored_threshold: Option<u32>,
    role: Option<&SigningRoleState<'_>>,
) -> ProposalState {
    let Some(role) = role else {
        return ProposalState::Unknown;
    };

    if seq_no <= role.last_seqno {
        // If a used number's update is in the queue, then the update is awaiting enactment.
        if let MultisigAction::Update(update) = action {
            if let Some(entry) = role.queue.iter().find(|entry| entry.action() == update) {
                return ProposalState::Queued {
                    update_id: *entry.id(),
                };
            }
        }

        return ProposalState::SequenceNumberUsed;
    }

    if role.missing_cancel_target(action) {
        return ProposalState::TargetNotQueued;
    }

    if stored_threshold.is_some_and(|stored| stored != u32::from(role.threshold))
        || collected
            .iter()
            .any(|signer| !role.signers.contains(signer))
    {
        return ProposalState::StaleSignatures;
    }

    if u64::from(role.max_gap) < seq_no - role.last_seqno {
        return ProposalState::TooEarly;
    }

    ProposalState::Open
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_asm_txs_admin::actions::{
        updates::{Defcon1Update, Defcon3Update},
        CancelAction, UpdateAction,
    };

    const UPDATE: UpdateAction = UpdateAction::Defcon3(Defcon3Update);

    #[test]
    fn sequence_boundaries() {
        let action = MultisigAction::Update(UPDATE);
        let mut role = SigningRoleState {
            last_seqno: 7,
            max_gap: 2,
            threshold: 1,
            signers: &[],
            queue: &[],
        };

        for (last, number, expected) in [
            (7, 7, ProposalState::SequenceNumberUsed),
            (7, 8, ProposalState::Open),
            (7, 9, ProposalState::Open),
            (7, 10, ProposalState::TooEarly),
            (0, u64::MAX, ProposalState::TooEarly),
            (u64::MAX - 1, u64::MAX, ProposalState::Open),
            (u64::MAX, u64::MAX, ProposalState::SequenceNumberUsed),
        ] {
            role.last_seqno = last;
            assert_eq!(
                proposal_state(&action, number, &[], None, Some(&role)),
                expected
            );
        }
    }

    #[test]
    fn queue_and_signer_changes_take_precedence() {
        let signer = P2wpkhAddress::from_byte_array([1; 20]);
        let other = P2wpkhAddress::from_byte_array([2; 20]);
        let queue = [QueuedUpdate::new(3, UPDATE, 100)];
        let role = SigningRoleState {
            last_seqno: 7,
            max_gap: 2,
            threshold: 1,
            signers: &[signer],
            queue: &queue,
        };
        let update = MultisigAction::Update(UPDATE);
        let check = |action, number, collected: &[P2wpkhAddress], threshold| {
            proposal_state(action, number, collected, threshold, Some(&role))
        };

        assert_eq!(
            proposal_state(&update, 7, &[], None, None),
            ProposalState::Unknown
        );
        assert_eq!(
            check(&update, 7, &[other], None),
            ProposalState::Queued { update_id: 3 }
        );
        assert_eq!(
            check(&update, 10, &[other], None),
            ProposalState::StaleSignatures
        );
        assert_eq!(
            check(&update, 8, &[signer], Some(2)),
            ProposalState::StaleSignatures
        );
        assert_eq!(check(&update, 8, &[signer], Some(1)), ProposalState::Open);

        for (id, target, expected) in [
            (3, UPDATE, ProposalState::Open),
            (4, UPDATE, ProposalState::TargetNotQueued),
            (
                3,
                UpdateAction::Defcon1(Defcon1Update),
                ProposalState::TargetNotQueued,
            ),
        ] {
            let cancel = MultisigAction::Cancel(CancelAction::new(id, target));
            assert_eq!(proposal_state(&cancel, 8, &[], None, Some(&role)), expected);
            assert_eq!(
                proposal_state(&cancel, 7, &[], None, Some(&role)),
                ProposalState::SequenceNumberUsed
            );
        }
    }
}

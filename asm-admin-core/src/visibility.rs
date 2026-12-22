//! Changes readable in the current ASM state. Sequence numbers and observation
//! intervals are handled by the status rule.
use strata_asm_admin_threshold_sig::ThresholdConfigUpdate;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::{MultisigAction, UpdateAction};

use crate::state::{AsmState, StateError};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Visible,
    NotThere,
    CannotRead,
}

use Change::*;

fn visible_if(present: bool) -> Change {
    if present {
        Visible
    } else {
        NotThere
    }
}

fn multisig_change(
    state: &AsmState,
    target: Role,
    config: &ThresholdConfigUpdate,
) -> Result<Change, StateError> {
    let current = state.authority(target)?;

    Ok(visible_if(
        current.threshold == config.new_threshold().get()
            && config
                .add_members()
                .iter()
                .all(|signer| current.signers.contains(signer))
            && !config
                .remove_members()
                .iter()
                .any(|signer| current.signers.contains(signer)),
    ))
}

pub(crate) fn change(
    action: &MultisigAction,
    state: &AsmState,
    harbor_was_active: bool,
    target_activation: Option<u32>,
) -> Result<Change, StateError> {
    let update = match action {
        MultisigAction::Update(update) => update,
        MultisigAction::Cancel(cancel) => {
            let Some(activation) = target_activation else {
                return Ok(CannotRead);
            };
            let still_queued = state
                .queue
                .iter()
                .any(|queued| queued.id() == cancel.target_id());

            // The ASM processes activations before cancels in the same block.
            return Ok(visible_if(!still_queued && state.height < activation));
        }
    };

    let change = match update {
        UpdateAction::OlStfVk(update) => {
            visible_if(state.checkpoint_predicates.iter().any(|current| {
                update.key().id() == current.id() && update.key().condition() == current.condition()
            }))
        }
        UpdateAction::AsmStfVk(_) | UpdateAction::EeStfVk(_) => CannotRead,
        UpdateAction::Sequencer(update) => visible_if(&state.sequencer_key == update.pub_key()),
        UpdateAction::OperatorSet(update) => {
            if update.add_members().is_empty() && !update.remove_members().is_empty() {
                // Removed indices cannot be reconstructed from today's operator set.
                CannotRead
            } else {
                visible_if(
                    update
                        .add_members()
                        .iter()
                        .all(|key| state.operators.contains(key)),
                )
            }
        }
        UpdateAction::Defcon1(_) if harbor_was_active => CannotRead,
        UpdateAction::Defcon1(_) | UpdateAction::Defcon3(_) => visible_if(state.safe_harbor_active),
        UpdateAction::SafeHarborAddress(update) => {
            visible_if(state.safe_harbor_address == update.address().as_descriptor().to_bytes())
        }
        UpdateAction::StrataAdminMultisig(update) => {
            multisig_change(state, Role::StrataAdministrator, update.config())?
        }
        UpdateAction::StrataSeqManagerMultisig(update) => {
            multisig_change(state, Role::StrataSequencerManager, update.config())?
        }
        UpdateAction::AlpenAdminMultisig(update) => {
            multisig_change(state, Role::AlpenAdministrator, update.config())?
        }
        // The administrator authorizes this rotation, but it changes the council.
        UpdateAction::StrataSecurityCouncilMultisig(update) => {
            multisig_change(state, Role::StrataSecurityCouncil, update.config())?
        }
    };

    Ok(change)
}

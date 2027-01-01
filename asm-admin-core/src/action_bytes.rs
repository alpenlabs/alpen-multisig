//! The `actionHex` bytes of a bundle. The ASM library encodes updates, but since v0.6 no longer
//! encodes a whole action, because a cancel carries only its target ID on chain.
//!
//! If these definitions change, then existing bundles and their IDs become invalid.
use ssz::{Decode, DecodeError, Encode};
use ssz_derive::{Decode, Encode};
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction, UpdateAction, UpdateId};

#[derive(Encode, Decode)]
#[ssz(enum_behaviour = "union")]
enum ActionBytes {
    Cancel(CancelBytes),
    Update(UpdateAction),
}

#[derive(Encode, Decode)]
struct CancelBytes {
    target_id: UpdateId,
    update: UpdateAction,
}

pub fn encode(action: &MultisigAction) -> Vec<u8> {
    match action {
        MultisigAction::Cancel(cancel) => ActionBytes::Cancel(CancelBytes {
            target_id: *cancel.target_id(),
            update: cancel.update().clone(),
        }),
        MultisigAction::Update(update) => ActionBytes::Update(update.clone()),
    }
    .as_ssz_bytes()
}

pub fn decode(bytes: &[u8]) -> Result<MultisigAction, DecodeError> {
    Ok(match ActionBytes::from_ssz_bytes(bytes)? {
        ActionBytes::Cancel(cancel) => {
            MultisigAction::Cancel(CancelAction::new(cancel.target_id, cancel.update))
        }
        ActionBytes::Update(update) => MultisigAction::Update(update),
    })
}

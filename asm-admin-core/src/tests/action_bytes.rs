//! `actionHex` values written with the ASM v0.5.0 library, which still encoded the whole action.
use super::{visibility::*, *};
use crate::action_bytes::{decode, encode};

/// One update per type, in the order of the fixture.
fn updates() -> [UpdateAction; 12] {
    let signers = || {
        ThresholdConfigUpdate::try_new(
            vec![signer(7), signer(8)],
            vec![signer(4)],
            NonZeroU8::new(2).unwrap(),
        )
        .unwrap()
    };
    let MultisigAction::Update(safe_harbor) = rotation(1).0.action().clone() else {
        panic!("expected update");
    };

    [
        UpdateAction::StrataAdminMultisig(StrataAdminMultisigUpdate::new(signers())),
        UpdateAction::StrataSeqManagerMultisig(StrataSeqManagerMultisigUpdate::new(signers())),
        UpdateAction::AlpenAdminMultisig(AlpenAdminMultisigUpdate::new(signers())),
        UpdateAction::StrataSecurityCouncilMultisig(StrataSecurityCouncilMultisigUpdate::new(
            signers(),
        )),
        operators(vec![operator(1), operator(2)], vec![3, 4]),
        UpdateAction::Sequencer(SequencerUpdate::new(operator(3))),
        UpdateAction::OlStfVk(OlStfVkUpdate::new(predicate(1))),
        UpdateAction::AsmStfVk(AsmStfVkUpdate::new(predicate(1))),
        UpdateAction::EeStfVk(EeStfVkUpdate::new(predicate(1))),
        DEFCON_ONE,
        DEFCON_THREE,
        safe_harbor,
    ]
}

#[test]
fn every_action_keeps_its_v0_5_bytes() {
    let fixture: Vec<[String; 2]> =
        serde_json::from_str(include_str!("action-bytes-v0.5.0.json")).unwrap();
    assert_eq!(fixture.len(), updates().len());

    for (update, [update_hex, cancel_hex]) in updates().into_iter().zip(fixture) {
        let cancel = MultisigAction::Cancel(CancelAction::new(0x0102_0304, update.clone()));

        for (action, encoded) in [
            (MultisigAction::Update(update), update_hex),
            (cancel, cancel_hex),
        ] {
            let bytes = hex::decode(encoded).unwrap();
            assert_eq!(decode(&bytes).unwrap(), action);
            assert_eq!(encode(&action), bytes);
        }
    }
}

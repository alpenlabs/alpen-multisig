//! The coordinator's enactment cases, applied to the status of a bundle where
//! they depend on sequence, queue or timing, and to the change alone otherwise.
pub(super) use std::num::NonZeroU8;

use super::*;
use crate::visibility::{
    change,
    Change::{self, *},
};
pub(super) use strata_asm_admin_threshold_sig::ThresholdConfigUpdate;
use strata_crypto::EvenPublicKey;
use strata_predicate::{PredicateKey, PredicateTypeId};

fn visible(action: UpdateAction, facts: &AsmState) -> Change {
    change(&MultisigAction::Update(action), facts, false, None).unwrap()
}

fn config(threshold: u8) -> ThresholdConfigUpdate {
    ThresholdConfigUpdate::try_new(vec![], vec![], NonZeroU8::new(threshold).unwrap()).unwrap()
}

pub(super) fn operator(seed: u8) -> EvenPublicKey {
    let secret = SecretKey::from_slice(&[seed; 32]).unwrap();

    EvenPublicKey::from(secret.public_key(SECP256K1).x_only_public_key().0)
}

pub(super) fn operators(add: Vec<EvenPublicKey>, remove: Vec<u32>) -> UpdateAction {
    UpdateAction::OperatorSet(OperatorSetUpdate::new(add, remove))
}

#[test]
fn consuming_a_number_cannot_prove_an_unchanged_signer_configuration() {
    let bundle = update(
        UpdateAction::StrataAdminMultisig(StrataAdminMultisigUpdate::new(config(2))),
        1,
    );
    let mut facts = state(100);
    let before = see(None, &bundle, &facts);
    assert_eq!(before.status(), Pending);
    consume(&mut facts, &bundle);
    assert_eq!(see(Some(&before), &bundle, &facts).status(), OutcomeUnknown);
}

#[test]
fn post_conditions_require_added_keys_present_and_removed_absent() {
    let change = ThresholdConfigUpdate::try_new(
        vec![signer(7)],
        vec![signer(4)],
        NonZeroU8::new(2).unwrap(),
    )
    .unwrap();
    let action = UpdateAction::StrataAdminMultisig(StrataAdminMultisigUpdate::new(change));
    let mut facts = state(100);
    assert_eq!(visible(action.clone(), &facts), NotThere);
    facts
        .authorities
        .get_mut(&ADMIN)
        .unwrap()
        .signers
        .push(signer(7));
    assert_eq!(visible(action.clone(), &facts), NotThere);
    facts.authorities.get_mut(&ADMIN).unwrap().signers.remove(1);
    assert_eq!(visible(action, &facts), Visible);
}

#[test]
fn operator_set_add_only_visible_when_keys_present() {
    let mut facts = state(100);
    facts.operators = [(0, operator(1)), (1, operator(2))].into();
    assert_eq!(
        visible(operators(vec![operator(1)], vec![]), &facts),
        Visible
    );
    assert_eq!(
        visible(operators(vec![operator(1)], vec![3]), &facts),
        Visible
    );
}

#[test]
fn operator_set_add_only_missing_key() {
    let mut facts = state(100);
    facts.operators = [(0, operator(1)), (1, operator(2))].into();
    assert_eq!(
        visible(operators(vec![operator(1), operator(3)], vec![]), &facts),
        NotThere
    );
}

#[test]
fn operator_set_removal_reads_permanent_indices() {
    let mut facts = state(100);
    facts.operators = [(0, operator(1)), (2, operator(3))].into();
    assert_eq!(visible(operators(vec![], vec![1]), &facts), Visible);
    assert_eq!(visible(operators(vec![], vec![1, 2]), &facts), NotThere);
    assert_eq!(
        visible(operators(vec![operator(1)], vec![2]), &facts),
        NotThere
    );
}

#[test]
fn readding_an_inactive_operator_does_not_make_it_visible() {
    use strata_asm_common::{SectionState, SectionStateExt, Subprotocol};
    use strata_asm_proto_bridge::BridgeSubprotoV1;

    let mut anchor = genesis();
    let section = anchor
        .sections
        .iter_mut()
        .find(|section| section.id == BridgeSubprotoV1::ID)
        .unwrap();
    let mut bridge = section.try_to_state::<BridgeSubprotoV1>().unwrap();
    let removed = *bridge.operators().operators()[0].musig2_pk();
    bridge.apply_operator_set_update(&[operator(1)], &[0]);
    bridge.apply_operator_set_update(&[removed], &[]);
    assert_eq!(bridge.operators().operators().len(), 2);
    *section = SectionState::from_state::<BridgeSubprotoV1>(&bridge).unwrap();
    let facts = AsmState::from_anchor(&anchor).unwrap();
    assert_eq!(facts.operators.len(), 1);
    assert_eq!(visible(operators(vec![removed], vec![]), &facts), NotThere);
    assert_eq!(visible(operators(vec![], vec![0]), &facts), Visible);
    assert_eq!(visible(operators(vec![], vec![1]), &facts), NotThere);
}

#[test]
fn operator_set_no_op_is_vacuously_visible() {
    assert_eq!(visible(operators(vec![], vec![]), &state(100)), Visible);
}

#[test]
fn defcon_one_needs_its_number_consumed() {
    let bundle = update(DEFCON_ONE, 2);
    let mut facts = state(100);
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 1;
    let before = see(None, &bundle, &facts);
    assert_eq!(before.status(), Pending);
    facts.safe_harbor_active = true;
    consume(&mut facts, &bundle);
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Enacted);
}

#[test]
fn defcon_one_cannot_claim_an_earlier_activation() {
    let bundle = update(DEFCON_ONE, 1);
    let mut facts = state(100);
    facts.safe_harbor_active = true;
    let before = see(None, &bundle, &facts);
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 2;
    assert_eq!(see(Some(&before), &bundle, &facts).status(), OutcomeUnknown);
}

#[test]
fn defcon_one_needs_active_harbor() {
    let bundle = update(DEFCON_ONE, 1);
    let mut facts = state(100);
    let before = see(None, &bundle, &facts);
    consume(&mut facts, &bundle);
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Superseded);
}

pub(super) fn predicate(seed: u8) -> PredicateKey {
    PredicateKey::try_new(PredicateTypeId::Bip340Schnorr, vec![seed; 32]).unwrap()
}

#[test]
fn ee_verification_key_cannot_be_read() {
    assert_eq!(
        visible(
            UpdateAction::EeStfVk(EeStfVkUpdate::new(predicate(1))),
            &state(100)
        ),
        CannotRead
    );
}

pub(super) fn rotation(seed: u8) -> (Bundle, Vec<u8>) {
    let descriptor =
        bitcoin_bosd::Descriptor::new_p2tr(&operator(seed).x_only_public_key().0.serialize())
            .unwrap();
    let bytes = descriptor.to_bytes();
    let address = strata_asm_bridge_types::SafeHarborAddress::try_from(descriptor).unwrap();

    (
        update(
            UpdateAction::SafeHarborAddress(SafeHarborAddressUpdate::new(address)),
            5,
        ),
        bytes,
    )
}

#[test]
fn frozen_safe_harbor_kept_the_old_destination() {
    let (bundle, _) = rotation(1);
    let mut facts = state(100);
    facts.safe_harbor_active = true;
    facts.safe_harbor_address = rotation(2).1;
    enqueue(&mut facts, &bundle, 101);
    let before = see(None, &bundle, &facts);
    facts.height += 1;
    facts.queue.clear();
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Superseded);
}

#[test]
fn matching_safe_harbor_address_without_sequence_is_pending() {
    let (bundle, address) = rotation(1);
    let mut facts = state(100);
    facts.safe_harbor_address = address;
    assert_eq!(see(None, &bundle, &facts).status(), Pending);
}

#[test]
fn installed_safe_harbor_address_after_activation_is_enacted() {
    let (bundle, address) = rotation(1);
    let mut facts = state(100);
    enqueue(&mut facts, &bundle, 101);
    let before = see(None, &bundle, &facts);
    facts.height += 1;
    facts.safe_harbor_address = address;
    facts.queue.clear();
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Enacted);
}

#[test]
fn safe_harbor_address_still_queued() {
    let (bundle, address) = rotation(1);
    let mut facts = state(100);
    facts.safe_harbor_address = address;
    enqueue(&mut facts, &bundle, 101);
    assert_eq!(see(None, &bundle, &facts).status(), AwaitingEnactment);
}

#[test]
fn installed_safe_harbor_address_with_later_number_consumed() {
    let (bundle, address) = rotation(1);
    let mut facts = state(100);
    enqueue(&mut facts, &bundle, 101);
    let before = see(None, &bundle, &facts);
    facts.authorities.get_mut(&ADMIN).unwrap().last_seqno = 9;
    facts.height += 1;
    facts.safe_harbor_address = address;
    facts.queue.clear();
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Enacted);
}

#[test]
fn defcon_three_needs_activation_and_active_harbor() {
    let bundle = update(DEFCON_THREE, 2);

    for (last, queued, active, height, expected) in [
        (2, false, true, 100, Enacted),
        (5, false, true, 100, Enacted),
        (1, false, true, 100, Pending),
        (2, true, true, 100, AwaitingEnactment),
        (2, false, false, 100, Superseded),
        (2, false, true, 99, Canceled),
    ] {
        let mut facts = state(99);
        enqueue(&mut facts, &bundle, 100);
        let before = see(None, &bundle, &facts);
        facts.height = height;
        facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = last;
        facts.safe_harbor_active = active;

        if !queued {
            facts.queue.clear();
        }

        assert_eq!(see(Some(&before), &bundle, &facts).status(), expected);
    }
}

#[test]
fn defcon_three_missing_observation_is_inconclusive() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    consume(&mut facts, &bundle);
    facts.safe_harbor_active = true;
    assert_eq!(see(None, &bundle, &facts).status(), OutcomeUnknown);
}

#[test]
fn defcon_three_zero_waiting_time_uses_asm_height_alone() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    facts.waiting_times.clear();
    let before = see(None, &bundle, &facts);
    facts.height += 1;
    consume(&mut facts, &bundle);
    facts.safe_harbor_active = true;
    assert_eq!(see(Some(&before), &bundle, &facts).status(), Enacted);
}

#[test]
fn predicate_keys_match_active_or_pending_by_type_and_condition() {
    let mut facts = state(100);
    facts.checkpoint_predicates = vec![predicate(3), predicate(4)];

    for (seed, expected) in [(3, Visible), (4, Visible), (5, NotThere)] {
        assert_eq!(
            visible(
                UpdateAction::OlStfVk(OlStfVkUpdate::new(predicate(seed))),
                &facts
            ),
            expected
        );
    }
}

fn council_rotation(threshold: u8) -> UpdateAction {
    UpdateAction::StrataSecurityCouncilMultisig(StrataSecurityCouncilMultisigUpdate::new(config(
        threshold,
    )))
}

#[test]
fn council_rotation_targets_the_council_and_the_administrator_authorizes_it() {
    let action = council_rotation(2);
    assert_eq!(action.required_role(), ADMIN);
    assert_eq!(visible(action, &state(100)), Visible);
}

#[test]
fn council_rotation_ignores_the_administrators_signer_set() {
    let change = ThresholdConfigUpdate::try_new(
        vec![signer(1)],
        vec![signer(3)],
        NonZeroU8::new(2).unwrap(),
    )
    .unwrap();
    let action = UpdateAction::StrataSecurityCouncilMultisig(
        StrataSecurityCouncilMultisigUpdate::new(change),
    );
    let mut facts = state(100);
    facts.authorities.get_mut(&ADMIN).unwrap().threshold = 1;
    assert_eq!(visible(action, &facts), Visible);
}

#[test]
fn council_rotation_ignores_the_councils_own_sequence_number() {
    let mut facts = state(100);
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 100;
    let bundle = update(council_rotation(2), 5);
    assert_eq!(see(None, &bundle, &facts).status(), Pending);
}

#[test]
fn administrator_signer_update_reads_own_threshold() {
    let action = UpdateAction::StrataAdminMultisig(StrataAdminMultisigUpdate::new(config(1)));
    let mut facts = state(100);
    assert_eq!(visible(action.clone(), &facts), NotThere);
    facts.authorities.get_mut(&ADMIN).unwrap().threshold = 1;
    assert_eq!(visible(action, &facts), Visible);
}

#[test]
fn missing_target_authority_is_a_read_error() {
    let mut facts = state(100);
    facts.authorities.remove(&COUNCIL);
    assert!(change(
        &MultisigAction::Update(council_rotation(2)),
        &facts,
        false,
        None
    )
    .is_err());
}

#[test]
fn asm_verification_key_cannot_be_read() {
    assert_eq!(
        visible(
            UpdateAction::AsmStfVk(AsmStfVkUpdate::new(predicate(1))),
            &state(100)
        ),
        CannotRead
    );
}

#[test]
fn every_multisig_variant_names_its_own_target_role() {
    let cases = [
        (
            UpdateAction::StrataAdminMultisig(StrataAdminMultisigUpdate::new(config(1))),
            ADMIN,
        ),
        (
            UpdateAction::StrataSeqManagerMultisig(StrataSeqManagerMultisigUpdate::new(config(1))),
            Role::StrataSequencerManager,
        ),
        (
            UpdateAction::AlpenAdminMultisig(AlpenAdminMultisigUpdate::new(config(1))),
            Role::AlpenAdministrator,
        ),
        (council_rotation(1), COUNCIL),
    ];

    for (action, role) in cases {
        let mut facts = state(100);
        facts.authorities.get_mut(&role).unwrap().threshold = 1;
        assert_eq!(visible(action, &facts), Visible);
    }
}

#[test]
fn sequencer_key_is_distinct_from_the_checkpoint_predicate() {
    let mut facts = state(100);
    facts.checkpoint_predicates.push(predicate(1));
    let action = UpdateAction::Sequencer(SequencerUpdate::new(operator(1)));
    assert_eq!(visible(action.clone(), &facts), NotThere);
    facts.sequencer_key = operator(1).into();
    assert_eq!(visible(action, &facts), Visible);
}

#[test]
fn an_immediate_change_already_in_force_cannot_be_attributed() {
    let mut facts = state(100);
    facts.waiting_times.clear();
    facts.safe_harbor_active = true;
    facts.sequencer_key = operator(7).into();

    for action in [
        DEFCON_THREE,
        UpdateAction::Sequencer(SequencerUpdate::new(operator(7))),
    ] {
        let bundle = update(action, 1);
        let before = see(None, &bundle, &facts);
        consume(&mut facts, &bundle);
        assert_eq!(see(Some(&before), &bundle, &facts).status(), OutcomeUnknown);
    }
}

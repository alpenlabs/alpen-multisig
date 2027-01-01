use bitcoin::{
    secp256k1::{Message, SecretKey, SECP256K1},
    Network,
};
use serde_json::json;
use strata_asm_admin_threshold_sig::P2wpkhAddress;
use strata_asm_admin_types::{Role, UpdateTxType};
use strata_asm_proto_administration::QueuedUpdate;
use strata_asm_txs_admin::{
    actions::{updates::*, CancelAction, MultisigAction, UpdateAction},
    signing_message::SigningMessage,
};
use strata_predicate::{PredicateKey, PredicateTypeId};

use crate::{
    action_bytes::encode,
    bundle::*,
    state::{decode_anchor, AsmState, Authority},
    status::{
        check_seq_no, matching_cancel, next_seq_no, observe, Observation, ObservedUpdate,
        SequenceError, Status::*,
    },
};

mod action_bytes;
mod visibility;

use visibility::operator;

const NETWORK: Network = Network::Regtest;
const NOW: u64 = 1_766_300_000;
const COUNCIL: Role = Role::StrataSecurityCouncil;
const ADMIN: Role = Role::StrataAdministrator;
const DEFCON_ONE: UpdateAction = UpdateAction::Defcon1(Defcon1Update);
const DEFCON_THREE: UpdateAction = UpdateAction::Defcon3(Defcon3Update);

fn signer(seed: u8) -> P2wpkhAddress {
    let secret = SecretKey::from_slice(&[seed; 32]).unwrap();

    P2wpkhAddress::from_pubkey(&secret.public_key(SECP256K1))
}

fn state(height: u32) -> AsmState {
    let authorities = [
        COUNCIL,
        ADMIN,
        Role::AlpenAdministrator,
        Role::StrataSequencerManager,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, role)| {
        let first = 2 * index as u8 + 1;

        (
            role,
            Authority {
                signers: vec![signer(first), signer(first + 1)],
                threshold: 2,
                last_seqno: 0,
            },
        )
    })
    .collect();

    AsmState {
        height,
        authorities,
        max_seqno_gap: 10,
        waiting_times: [(UpdateTxType::Defcon3, 5)].into(),
        queue: vec![],
        safe_harbor_active: false,
        safe_harbor_address: vec![],
        operators: Default::default(),
        sequencer_key: [0; 32].into(),
        checkpoint_predicates: vec![],
    }
}

fn file(action: MultisigAction, seq_no: u64, seeds: &[u8]) -> BundleFile {
    file_for_network(action, seq_no, seeds, NETWORK)
}

fn file_for_network(
    action: MultisigAction,
    seq_no: u64,
    seeds: &[u8],
    network: Network,
) -> BundleFile {
    let digest = SigningMessage::for_action(&action, seq_no, network).compute_sighash();
    let message = Message::from_digest(digest.0);
    let signatures = seeds
        .iter()
        .map(|seed| {
            let secret = SecretKey::from_slice(&[*seed; 32]).unwrap();

            SignatureFile {
                signer_pubkey: secret.public_key(SECP256K1).to_string(),
                signature_hex: hex::encode(
                    SECP256K1.sign_ecdsa(&message, &secret).serialize_compact(),
                ),
            }
        })
        .collect();

    BundleFile {
        bundle_type: BUNDLE_TYPE.into(),
        version: BUNDLE_VERSION,
        network,
        created_at_unix_seconds: NOW,
        seq_no,
        action_hex: hex::encode(encode(&action)),
        sent_reveals: vec![],
        signatures,
    }
}

fn check(file: BundleFile) -> Checked {
    check_incoming(file, NETWORK, NOW, &state(1).authorities).unwrap()
}

fn update(action: UpdateAction, seq_no: u64) -> Bundle {
    check(file(MultisigAction::Update(action), seq_no, &[])).bundle
}

fn see(previous: Option<&Observation>, bundle: &Bundle, state: &AsmState) -> Observation {
    observe(previous, bundle, state, NOW).unwrap()
}

fn consume(state: &mut AsmState, bundle: &Bundle) {
    state
        .authorities
        .get_mut(&bundle.role())
        .unwrap()
        .last_seqno = bundle.seq_no();
}

fn enqueue(state: &mut AsmState, bundle: &Bundle, activation: u32) {
    let MultisigAction::Update(action) = bundle.action() else {
        panic!("expected update");
    };
    consume(state, bundle);
    state
        .queue
        .push(QueuedUpdate::new(7, action.clone(), activation));
}

fn genesis() -> strata_asm_common::AnchorState {
    use strata_asm_common::AsmSpec;
    use strata_asm_params::AsmParams;
    use strata_asm_spec::StrataAsmSpec;

    let example = include_str!("../../scripts/asm-params.example.json").replace(
        "REPLACE_WITH_64_HEX_CHARS_FROM_getblockhash_101",
        &"00".repeat(32),
    );
    let params: AsmParams = serde_json::from_str(&example).unwrap();

    StrataAsmSpec.construct_genesis_state(&params.genesis)
}

#[test]
fn one_anchor_supplies_all_facts() {
    let anchor = genesis();
    let decoded = decode_anchor(&json!({"cur_state": anchor})).unwrap();
    let facts = AsmState::from_anchor(&decoded).unwrap();
    assert_eq!(facts.height, 101);
    assert_eq!(facts.authorities.len(), 4);
    assert_eq!(facts.authorities[&ADMIN].signers.len(), 3);
    assert_eq!(facts.authorities[&ADMIN].threshold, 2);
    assert_eq!(facts.authorities[&ADMIN].last_seqno, 0);
    assert_eq!(facts.max_seqno_gap, 10);
    assert_eq!(
        facts.waiting_time(&MultisigAction::Update(DEFCON_THREE)),
        144
    );
    assert_eq!(facts.waiting_time(&MultisigAction::Update(DEFCON_ONE)), 0);
    assert!(facts.queue.is_empty());
    assert!(!facts.safe_harbor_active);
    assert_eq!(facts.operators.len(), 1);
    assert_eq!(facts.checkpoint_predicates.len(), 1);
    assert_eq!(facts.safe_harbor_address[1..], facts.sequencer_key.0);
}

#[test]
fn missing_or_malformed_anchor_fails_the_read() {
    for invalid in [
        json!({}),
        json!({"cur_state": null}),
        json!({"cur_state": [256]}),
        json!({"cur_state": [1]}),
    ] {
        assert!(decode_anchor(&invalid).is_err());
    }
}

#[test]
fn export_is_exact_and_id_matches_the_coordinator() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 42, &[1]);
    let bundle = check(source.clone()).bundle;
    assert_eq!(
        bundle.id().to_string(),
        "fb52409b3f2134fb2687ce8f90a2435a94c43dee250d2f5ce605cde19088d8f3"
    );
    let exported = bundle.to_file();
    assert_eq!(
        serde_json::to_value(&exported).unwrap(),
        json!({
            "type": "strata-asm-proposal-bundle",
            "version": 1, "network": "regtest", "createdAtUnixSeconds": NOW,
            "seqNo": 42, "actionHex": "0109",
            "sentReveals": [],
            "signatures": [{"signerPubkey": source.signatures[0].signer_pubkey, "signatureHex": source.signatures[0].signature_hex}]
        })
    );
    assert_eq!(
        check(BundleFile::from_json(&exported.to_json()).unwrap()).bundle,
        bundle
    );
}

#[test]
fn extra_missing_duplicate_and_mistyped_fields_are_refused() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    let text = source.to_json();
    assert!(BundleFile::from_json(&json!(source.signatures).to_string()).is_err());
    let mut extra = json!(source);
    extra["signatures"][0]["role"] = json!("council");

    for (invalid, problem) in [
        (extra.to_string(), "role"),
        (text.replace("\"sentReveals\": [],", ""), "sentReveals"),
        (text.replacen('{', "{\"status\":\"approved\",", 1), "status"),
        (text.replacen('{', "{\"seqNo\":2,", 1), "seqNo"),
        (text.replace("\"seqNo\": 1,", ""), "seqNo"),
        (text.replace("\"seqNo\": 1", "\"seqNo\": -1"), "seqNo"),
        (format!("{text} {{}}"), "trailing"),
    ] {
        let error = BundleFile::from_json(&invalid).unwrap_err().to_string();
        assert!(error.contains(problem), "{error}");
    }
}

#[test]
fn wrong_type_version_network_and_bad_action_are_refused() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[]);
    let receive = |file| check_incoming(file, NETWORK, NOW, &state(1).authorities).unwrap_err();
    assert_eq!(
        receive(BundleFile {
            bundle_type: "proposal".into(),
            ..source.clone()
        }),
        BundleError::WrongType
    );
    assert_eq!(
        receive(BundleFile {
            version: 2,
            ..source.clone()
        }),
        BundleError::Version(2)
    );
    assert!(matches!(
        receive(BundleFile {
            network: Network::Signet,
            ..source.clone()
        }),
        BundleError::Network { .. }
    ));

    for action_hex in ["xyz", "deadbeef", ""] {
        assert!(matches!(
            receive(BundleFile {
                action_hex: action_hex.into(),
                ..source.clone()
            }),
            BundleError::Action(_)
        ));
    }
}

#[test]
fn an_update_with_a_malformed_verification_key_is_refused() {
    const MAINNET_KEY: &str = include_str!("tests/mainnet-groth16-key.hex");

    let action = |condition: Vec<u8>| {
        let key = PredicateKey::try_new(PredicateTypeId::Sp1Groth16, condition).unwrap();

        MultisigAction::Update(UpdateAction::OlStfVk(OlStfVkUpdate::new(key)))
    };
    let key = hex::decode(MAINNET_KEY.trim()).unwrap();
    check(file(action(key.clone()), 1, &[1]));

    let truncated = file(action(key[..356].to_vec()), 1, &[1]);
    assert!(matches!(
        check_incoming(truncated, NETWORK, NOW, &state(1).authorities),
        Err(BundleError::Action(_))
    ));
}

fn assert_left_out(source: BundleFile) {
    let key = source.signatures[0].signer_pubkey.clone();
    let received = check(source);
    assert_eq!(received.left_out.len(), 1);
    assert_eq!(received.left_out[0].signer_pubkey, key);
    assert!(received.bundle.to_file().signatures.is_empty());
}

#[test]
fn signature_for_another_sequence_number_is_left_out() {
    let mut source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    source.seq_no = 2;
    assert_left_out(source);
}

#[test]
fn signature_for_another_action_is_left_out() {
    let mut source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    source.action_hex = hex::encode(encode(&MultisigAction::Update(DEFCON_THREE)));
    assert_left_out(source);
}

#[test]
fn a_rewritten_network_does_not_move_a_signature() {
    let mut source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    source.network = Network::Signet;
    let received = check_incoming(source, Network::Signet, NOW, &state(1).authorities).unwrap();
    assert_eq!(received.left_out.len(), 1);
    assert!(received.bundle.to_file().signatures.is_empty());
}

#[test]
fn another_roles_signer_is_named_but_valid_signatures_survive() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[3, 1]);
    let received = check(source.clone());
    assert_eq!(
        received.left_out[0].signer_pubkey,
        source.signatures[0].signer_pubkey
    );
    assert_eq!(received.bundle.to_file().signatures, source.signatures[1..]);
}

#[test]
fn cancel_requires_the_embedded_updates_role() {
    let action = MultisigAction::Cancel(CancelAction::new(7, DEFCON_THREE));
    let received = check(file(action, 2, &[1, 3]));
    assert_eq!(received.bundle.role(), COUNCIL);
    assert_eq!(received.left_out.len(), 1);
    assert_eq!(received.bundle.to_file().signatures.len(), 1);
}

#[test]
fn wrong_signing_key_and_malformed_public_keys_are_named() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    let other = file(MultisigAction::Update(DEFCON_ONE), 1, &[2]);
    let secret = SecretKey::from_slice(&[1; 32]).unwrap();

    for key in [
        other.signatures[0].signer_pubkey.clone(),
        "xyz".into(),
        "ff".repeat(33),
        hex::encode(secret.public_key(SECP256K1).serialize_uncompressed()),
    ] {
        let mut bad = source.clone();
        bad.signatures[0].signer_pubkey = key;
        assert_left_out(bad);
    }
}

#[test]
fn invalid_compact_and_recoverable_signatures_are_named() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);

    for signature in [
        "xyz".into(),
        "ff".repeat(64),
        "00".repeat(64),
        format!("{}00", source.signatures[0].signature_hex),
    ] {
        let mut bad = source.clone();
        bad.signatures[0].signature_hex = signature;
        assert_left_out(bad);
    }
}

#[test]
fn duplicate_signer_counts_once_even_in_uppercase() {
    let mut source = file(MultisigAction::Update(DEFCON_ONE), 1, &[1, 1]);
    source.signatures[1].signer_pubkey.make_ascii_uppercase();
    let received = check(source);
    assert_eq!(received.left_out.len(), 1);
    assert_eq!(received.bundle.to_file().signatures.len(), 1);
    assert_eq!(see(None, &received.bundle, &state(1)).status(), Pending);
}

#[test]
fn missing_signer_list_fails_the_check() {
    let source = file(MultisigAction::Update(DEFCON_ONE), 1, &[]);
    assert_eq!(
        check_incoming(source, NETWORK, NOW, &Default::default()).unwrap_err(),
        BundleError::MissingSigners(COUNCIL)
    );
}

#[test]
fn merge_is_a_union_in_either_order_and_caps_only_incoming_time() {
    let mut first = file(MultisigAction::Update(DEFCON_ONE), 1, &[1]);
    let mut second = file(MultisigAction::Update(DEFCON_ONE), 1, &[2]);
    first.created_at_unix_seconds = NOW - 1;
    second.created_at_unix_seconds = u64::MAX;
    let first = check(first).bundle;
    let second = check(second).bundle;
    let mut forward = first.clone();
    let mut reverse = second.clone();
    forward.merge(&second).unwrap();
    reverse.merge(&first).unwrap();
    forward.merge(&first).unwrap();
    assert_eq!(forward, reverse);
    assert_eq!(forward.created_at(), NOW);
    assert_eq!(forward.to_file().signatures.len(), 2);
    assert_eq!(forward.id(), first.id());
}

#[test]
fn same_signer_keeps_the_smaller_valid_signature_within_and_between_files() {
    let action = MultisigAction::Update(DEFCON_ONE);
    let mut source = file(action.clone(), 1, &[1, 1]);
    let secret = SecretKey::from_slice(&[1; 32]).unwrap();
    let message = Message::from_digest(
        SigningMessage::for_action(&action, 1, NETWORK)
            .compute_sighash()
            .0,
    );
    source.signatures[1].signature_hex = hex::encode(
        SECP256K1
            .sign_ecdsa_with_noncedata(&message, &secret, &[4; 32])
            .serialize_compact(),
    );
    assert_ne!(source.signatures[0], source.signatures[1]);
    let smaller = source
        .signatures
        .iter()
        .map(|entry| &entry.signature_hex)
        .min()
        .unwrap()
        .clone();

    for _ in 0..2 {
        let received = check(source.clone());
        assert_eq!(received.left_out[0].reason, "duplicate signer");
        assert_eq!(
            received.bundle.to_file().signatures[0].signature_hex,
            smaller
        );
        let mut first = check(BundleFile {
            signatures: vec![source.signatures[0].clone()],
            ..source.clone()
        })
        .bundle;
        let second = check(BundleFile {
            signatures: vec![source.signatures[1].clone()],
            ..source.clone()
        })
        .bundle;
        first.merge(&second).unwrap();
        assert_eq!(first, received.bundle);
        source.signatures.reverse();
    }
}

#[test]
fn different_actions_numbers_and_networks_do_not_merge() {
    let original = update(DEFCON_ONE, 1);
    let mut other = original.to_file();
    other.network = Network::Signet;
    let foreign = check_incoming(other, Network::Signet, NOW, &state(1).authorities)
        .unwrap()
        .bundle;

    for different in [update(DEFCON_THREE, 1), update(DEFCON_ONE, 2), foreign] {
        let mut held = original.clone();
        assert_eq!(held.merge(&different), Err(BundleError::DifferentBundles));
        assert_eq!(held, original);
    }
}

#[test]
fn approval_depends_on_this_refreshs_signers_and_threshold() {
    let bundle = check(file(MultisigAction::Update(DEFCON_THREE), 1, &[1, 2])).bundle;
    let mut facts = state(100);
    let approved = see(None, &bundle, &facts);
    assert_eq!(approved.status(), Approved);
    facts.authorities.get_mut(&COUNCIL).unwrap().signers[0] = signer(4);
    let pending = see(Some(&approved), &bundle, &facts);
    assert_eq!(pending.status(), Pending);
    facts.authorities.get_mut(&COUNCIL).unwrap().threshold = 1;
    assert_eq!(see(Some(&pending), &bundle, &facts).status(), Approved);
}

#[test]
fn pending_and_approved_expire_after_seven_days_until_the_number_is_used() {
    let deadline = NOW + 7 * 86400;

    for seeds in [&[1][..], &[1, 2]] {
        let bundle = check(file(MultisigAction::Update(DEFCON_THREE), 1, seeds)).bundle;
        let mut facts = state(100);
        assert!(!bundle.is_expired(deadline - 1));
        assert!(!bundle.is_expired(0));
        assert!(bundle.is_expired(deadline));
        let expired = observe(None, &bundle, &facts, deadline).unwrap();
        assert_eq!(expired.status(), Expired);
        enqueue(&mut facts, &bundle, 105);
        assert_eq!(
            observe(Some(&expired), &bundle, &facts, deadline)
                .unwrap()
                .status(),
            AwaitingEnactment
        );
    }
}

#[test]
fn next_number_uses_pending_and_approved_of_this_network_and_role_only() {
    let mut facts = state(1);
    let pending = check(file(MultisigAction::Update(DEFCON_ONE), 4, &[1])).bundle;
    let approved = check(file(MultisigAction::Update(DEFCON_THREE), 6, &[1, 2])).bundle;
    let mut old = file(MultisigAction::Update(DEFCON_ONE), 8, &[1]);
    old.created_at_unix_seconds -= LIFETIME_SECONDS;
    let expired = check(old).bundle;
    let other_role = check(file(
        MultisigAction::Update(UpdateAction::Sequencer(SequencerUpdate::new(operator(1)))),
        12,
        &[7],
    ))
    .bundle;
    let other = file_for_network(MultisigAction::Update(DEFCON_ONE), 9, &[1], Network::Signet);
    let foreign = check_incoming(other, Network::Signet, NOW, &facts.authorities)
        .unwrap()
        .bundle;
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [&pending], NOW).unwrap(),
        5
    );
    let held = [&pending, &approved, &expired, &other_role, &foreign];
    assert_eq!(next_seq_no(&facts, NETWORK, COUNCIL, held, NOW).unwrap(), 7);
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 15;
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, held, NOW).unwrap(),
        16
    );
}

#[test]
fn gap_is_inclusive_and_neither_sequence_nor_time_wraps() {
    let mut facts = state(u32::MAX);
    let signed = |number| check(file(MultisigAction::Update(DEFCON_ONE), number, &[1])).bundle;
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [&signed(9)], NOW).unwrap(),
        10
    );
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [&signed(10), &signed(1)], NOW).unwrap(),
        2
    );
    let full: Vec<_> = (1..=10).map(signed).collect();
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, &full, NOW).unwrap(),
        1
    );

    let mut source = file(MultisigAction::Update(DEFCON_ONE), u64::MAX, &[1]);
    source.created_at_unix_seconds = u64::MAX;
    let bundle = check_incoming(source, NETWORK, u64::MAX, &facts.authorities)
        .unwrap()
        .bundle;
    assert!(!bundle.is_expired(u64::MAX));
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = u64::MAX - 2;
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [&bundle], NOW).unwrap(),
        u64::MAX - 1
    );
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = u64::MAX - 1;
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [], NOW).unwrap(),
        u64::MAX
    );
    assert_eq!(
        next_seq_no(&facts, NETWORK, COUNCIL, [&bundle], NOW).unwrap(),
        u64::MAX
    );
    consume(&mut facts, &bundle);
    assert!(matches!(
        next_seq_no(&facts, NETWORK, COUNCIL, [], NOW),
        Err(SequenceError::Exhausted)
    ));
}

#[test]
fn already_over_or_two_blocks_apart_stays_unknown() {
    let bundle = update(DEFCON_ONE, 1);
    let mut facts = state(98);
    let before = see(None, &bundle, &facts);
    facts.height = 100;
    facts.safe_harbor_active = true;
    consume(&mut facts, &bundle);

    for previous in [None, Some(&before)] {
        let over = see(previous, &bundle, &facts);
        assert_eq!(over.status(), OutcomeUnknown);
        assert_eq!(see(Some(&over), &bundle, &facts).status(), OutcomeUnknown);
    }
}

#[test]
fn same_sequence_number_used_by_another_action() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    let before = see(None, &bundle, &facts);
    facts.height += 1;
    facts.safe_harbor_active = true;
    consume(&mut facts, &update(DEFCON_ONE, 1));
    let over = see(Some(&before), &bundle, &facts);
    assert_eq!(over.status(), Superseded);
    facts.height += 3;
    assert_eq!(see(Some(&over), &bundle, &facts).status(), Superseded);
}

#[test]
fn queued_then_gone_across_two_blocks_is_unknown_unless_early() {
    let bundle = update(DEFCON_THREE, 1);

    for (activation, expected) in [(102, OutcomeUnknown), (103, Canceled)] {
        let mut facts = state(100);
        enqueue(&mut facts, &bundle, activation);
        let queued = see(None, &bundle, &facts);
        assert_eq!(queued.status(), AwaitingEnactment);
        facts.queue.clear();
        facts.height = 102;
        let over = see(Some(&queued), &bundle, &facts);
        assert_eq!(over.status(), expected);
        facts.height = 110;
        assert_eq!(see(Some(&over), &bundle, &facts).status(), expected);
    }
}

#[test]
fn reorganization_back_to_unused_or_queued_starts_over() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    enqueue(&mut facts, &bundle, 101);
    let queued = see(None, &bundle, &facts);
    facts.queue.clear();
    facts.height = 101;
    facts.safe_harbor_active = true;
    let over = see(Some(&queued), &bundle, &facts);
    assert_eq!(over.status(), Enacted);
    facts.safe_harbor_active = false;
    assert_eq!(see(Some(&over), &bundle, &facts).status(), Enacted);
    assert_eq!(see(Some(&over), &bundle, &state(99)).status(), Pending);
    facts.height = 100;
    enqueue(&mut facts, &bundle, 101);
    let queued_again = see(Some(&over), &bundle, &facts);
    assert_eq!(queued_again.status(), AwaitingEnactment);
    facts.height = 101;
    facts.queue.clear();
    assert_eq!(
        see(Some(&queued_again), &bundle, &facts).status(),
        Superseded
    );
}

#[test]
fn unreadable_update_depends_on_prior_queue_observation() {
    let key = strata_predicate::PredicateKey::try_new(
        strata_predicate::PredicateTypeId::Bip340Schnorr,
        vec![1; 32],
    )
    .unwrap();
    let bundle = update(UpdateAction::AsmStfVk(AsmStfVkUpdate::new(key)), 1);
    let mut facts = state(100);
    let unused = see(None, &bundle, &facts);
    enqueue(&mut facts, &bundle, 101);
    let queued = see(None, &bundle, &facts);
    facts.queue.clear();
    facts.height = 101;
    assert_eq!(see(Some(&unused), &bundle, &facts).status(), OutcomeUnknown);
    assert_eq!(see(Some(&queued), &bundle, &facts).status(), Enacted);
}

#[test]
fn cancel_needs_a_matching_target_before_and_early_removal_after() {
    let target = update(DEFCON_THREE, 1);
    let cancel = check(file(
        MultisigAction::Cancel(CancelAction::new(7, DEFCON_THREE)),
        2,
        &[],
    ))
    .bundle;
    let mut facts = state(100);
    let unseen = see(None, &cancel, &facts);
    enqueue(&mut facts, &target, 102);
    let before = see(None, &cancel, &facts);
    consume(&mut facts, &cancel);
    facts.height = 101;
    assert_eq!(see(Some(&before), &cancel, &facts).status(), Superseded);
    facts.queue.clear();
    assert_eq!(see(Some(&before), &cancel, &facts).status(), Enacted);
    assert_eq!(see(Some(&unseen), &cancel, &facts).status(), OutcomeUnknown);
}

#[test]
fn target_activated_before_cancel_in_the_same_block() {
    let target = update(DEFCON_THREE, 1);
    let cancel = check(file(
        MultisigAction::Cancel(CancelAction::new(7, DEFCON_THREE)),
        2,
        &[],
    ))
    .bundle;
    let mut facts = state(100);
    enqueue(&mut facts, &target, 101);
    let before = see(None, &cancel, &facts);
    let queued = see(None, &target, &facts);
    facts.height += 1;
    facts.queue.clear();
    facts.safe_harbor_active = true;
    consume(&mut facts, &cancel);
    assert_eq!(see(Some(&queued), &target, &facts).status(), Enacted);
    assert_eq!(see(Some(&before), &cancel, &facts).status(), Superseded);
}

#[test]
fn an_observation_of_a_different_bundle_is_no_evidence() {
    let bundle = update(DEFCON_ONE, 1);
    let mut facts = state(100);
    let unrelated = see(None, &update(DEFCON_THREE, 1), &facts);
    consume(&mut facts, &bundle);
    facts.safe_harbor_active = true;
    assert_eq!(
        see(Some(&unrelated), &bundle, &facts).status(),
        OutcomeUnknown
    );
}

#[test]
fn stored_union_preserves_signatures_through_rotation_and_clock_rollback() {
    let first = check(file(MultisigAction::Update(DEFCON_ONE), 1, &[1])).bundle;
    let mut facts = state(100);
    facts.authorities.get_mut(&COUNCIL).unwrap().signers[0] = signer(4);
    let incoming = check_incoming(
        file(MultisigAction::Update(DEFCON_ONE), 1, &[2]),
        NETWORK,
        NOW - 1,
        &facts.authorities,
    )
    .unwrap()
    .bundle;
    let merged = incoming.merge_into_stored(first.to_file()).unwrap();
    let mut expected = first.clone();
    expected.merge(&incoming).unwrap();
    assert_eq!(merged, expected.to_file());
    assert_eq!(
        expected
            .current_signatures(&facts.authorities[&COUNCIL])
            .count(),
        1
    );
    assert_eq!(
        incoming.merge_into_stored(update(DEFCON_THREE, 1).to_file()),
        Err(StoredBundleError::Mismatch)
    );
    let mut corrupt = first.to_file();
    corrupt.signatures[0].signature_hex = "00".repeat(64);
    assert!(matches!(
        incoming.merge_into_stored(corrupt),
        Err(StoredBundleError::Signature(_))
    ));
}

#[test]
fn canceled_update_stays_canceled_when_the_same_action_is_queued_again() {
    let first = update(DEFCON_THREE, 1);
    let later = update(DEFCON_THREE, 3);
    let mut facts = state(100);
    enqueue(&mut facts, &first, 105);
    let queued = see(None, &first, &facts);
    facts.queue.clear();
    facts.height += 1;
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 2;
    let canceled = see(Some(&queued), &first, &facts);
    assert_eq!(canceled.status(), Canceled);
    assert_eq!(
        canceled.update(),
        Some(ObservedUpdate {
            update_id: 7,
            activation_height: 105
        })
    );
    consume(&mut facts, &later);
    facts.height += 1;
    facts.queue.push(QueuedUpdate::new(8, DEFCON_THREE, 107));
    let still_canceled = see(Some(&canceled), &first, &facts);
    assert_eq!(still_canceled.status(), Canceled);
    assert_eq!(still_canceled.update(), canceled.update());
    assert_eq!(see(None, &later, &facts).status(), AwaitingEnactment);
    facts.queue.clear();
    facts.safe_harbor_active = true;
    facts.height = 107;
    assert_eq!(
        see(Some(&still_canceled), &first, &facts).status(),
        Canceled
    );
}

#[test]
fn queued_update_needs_both_original_id_and_action() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    enqueue(&mut facts, &bundle, 105);
    let queued = see(None, &bundle, &facts);
    facts
        .queue
        .insert(0, QueuedUpdate::new(8, DEFCON_THREE, 110));
    let still_queued = see(Some(&queued), &bundle, &facts);
    assert_eq!(still_queued.update(), queued.update());
    facts.queue[1] = QueuedUpdate::new(7, DEFCON_ONE, 105);
    let canceled = see(Some(&still_queued), &bundle, &facts);
    assert_eq!(canceled.status(), Canceled);
    let unused = see(Some(&canceled), &bundle, &state(99));
    assert_eq!(unused.update(), None);
    assert_eq!(
        see(Some(&unused), &bundle, &facts)
            .update()
            .unwrap()
            .update_id,
        8
    );
}

#[test]
fn first_seen_over_cannot_reopen_from_a_queue_entry_without_a_remembered_id() {
    let bundle = update(DEFCON_THREE, 1);
    let mut facts = state(100);
    consume(&mut facts, &bundle);
    let over = see(None, &bundle, &facts);
    enqueue(&mut facts, &bundle, 105);
    let later = see(Some(&over), &bundle, &facts);
    assert_eq!(later.status(), OutcomeUnknown);
    assert_eq!(later.update(), None);
}

#[test]
fn numbers_are_held_only_by_a_current_signature() {
    let unsigned = update(DEFCON_ONE, u64::MAX);
    let signed = check(file(MultisigAction::Update(DEFCON_ONE), 8, &[1])).bundle;
    let mut facts = state(100);
    let held = [&unsigned, &signed];
    assert_eq!(next_seq_no(&facts, NETWORK, COUNCIL, held, NOW).unwrap(), 9);
    facts.authorities.get_mut(&COUNCIL).unwrap().signers[0] = signer(4);
    assert_eq!(next_seq_no(&facts, NETWORK, COUNCIL, held, NOW).unwrap(), 1);
}

#[test]
fn create_cancel_and_send_check_only_the_asm_range() {
    let mut facts = state(100);
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = 3;

    for used in [0, 2, 3] {
        assert!(matches!(
            check_seq_no(&facts, COUNCIL, used),
            Err(SequenceError::Used { .. })
        ));
    }

    assert!(check_seq_no(&facts, COUNCIL, 4).is_ok());
    assert!(check_seq_no(&facts, COUNCIL, 13).is_ok());
    assert!(matches!(
        check_seq_no(&facts, COUNCIL, 14),
        Err(SequenceError::Gap { .. })
    ));
    facts.authorities.get_mut(&COUNCIL).unwrap().last_seqno = u64::MAX - 1;
    assert!(check_seq_no(&facts, COUNCIL, u64::MAX).is_ok());
    assert!(matches!(
        check_seq_no(&facts, COUNCIL, 1),
        Err(SequenceError::Used { .. })
    ));
}

#[test]
fn cancel_selection_matches_the_target_and_orders_by_number_and_outcome() {
    let cancel = |id, action, number| {
        check(file(
            MultisigAction::Cancel(CancelAction::new(id, action)),
            number,
            &[1],
        ))
        .bundle
    };
    let wrong_id = cancel(8, DEFCON_THREE, 2);
    let wrong_action = cancel(7, DEFCON_ONE, 3);
    let first = cancel(7, DEFCON_THREE, 4);
    let last = cancel(7, DEFCON_THREE, u64::MAX);
    let candidates = [
        (&wrong_id, Pending),
        (&wrong_action, Pending),
        (&last, Approved),
        (&first, Pending),
    ];
    assert_eq!(
        matching_cancel(NETWORK, &DEFCON_THREE, 7, candidates),
        Some(&first)
    );
    assert_eq!(
        matching_cancel(
            NETWORK,
            &DEFCON_THREE,
            7,
            [(&first, Superseded), (&last, Pending)]
        ),
        Some(&last)
    );
    assert_eq!(
        matching_cancel(
            NETWORK,
            &DEFCON_THREE,
            7,
            [(&last, OutcomeUnknown), (&first, Enacted)]
        ),
        Some(&last)
    );
    assert_eq!(matching_cancel(NETWORK, &DEFCON_THREE, 9, candidates), None);
}

#[test]
fn coordinator_list_contains_plain_bundle_files() {
    let source = update(DEFCON_THREE, 1).to_file();
    let list: crate::wire::ListResponse = vec![source.clone()];
    assert_eq!(serde_json::to_value(list).unwrap(), json!([source]));
}

#[test]
fn reveals_merge_by_bytes_only_for_the_same_action_and_number() {
    use bitcoin::{absolute, transaction, Transaction, TxIn, TxOut};
    use strata_asm_admin_threshold_sig::{IndexedSignature, SignatureSet};
    use strata_asm_txs_admin::parser::SignedPayload;
    use strata_l1_envelope_fmt::EnvelopeScriptBuilder;
    use strata_l1_txfmt::{MagicBytes, ParseConfig};

    let reveal = |action: MultisigAction, number, signature| {
        let tag = action.tag();
        let signatures =
            SignatureSet::new(vec![IndexedSignature::new(0, [signature; 65])]).unwrap();
        let payload = SignedPayload::new(number, action, signatures).into_envelope_bytes();
        let script = EnvelopeScriptBuilder::with_pubkey(&[1; 32])
            .unwrap()
            .add_envelope(&payload)
            .unwrap()
            .build_without_min_check()
            .unwrap();
        let mut input = TxIn::default();
        input.witness.push([0; 64]);
        input.witness.push(script.as_bytes());
        input.witness.push([0xc0; 33]);

        bitcoin::consensus::encode::serialize_hex(&Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![input],
            output: vec![TxOut {
                value: bitcoin::Amount::ZERO,
                script_pubkey: ParseConfig::new(MagicBytes::new(*b"ALPN"))
                    .encode_script_buf(&tag.as_ref())
                    .unwrap(),
            }],
        })
    };
    let action = MultisigAction::Update(DEFCON_ONE);
    let first = reveal(action.clone(), 1, 1);
    let second = reveal(action.clone(), 1, 2);
    let mut source = file(action.clone(), 1, &[]);
    let id = check(source.clone()).bundle.id();
    source.sent_reveals = vec![
        "invalid".into(),
        "ff".into(),
        first.clone(),
        first.to_uppercase(),
        reveal(action, 2, 1),
        reveal(MultisigAction::Update(DEFCON_THREE), 1, 1),
    ];
    let mut bundle = check(source.clone()).bundle;
    assert_eq!(bundle.to_file().sent_reveals, [first]);

    source.sent_reveals = vec![second];
    let other = check(source).bundle;
    let stored = other.merge_into_stored(bundle.to_file()).unwrap();
    bundle.merge(&other).unwrap();
    assert_eq!(bundle.id(), id);
    assert_eq!(bundle.to_file(), stored);
    assert_eq!(stored.sent_reveals.len(), 2);
    assert!(stored.signatures.is_empty());
}

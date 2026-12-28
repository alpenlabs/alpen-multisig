//! Defcon 1 and Defcon 3 against a real regtest ASM, signed and broadcast through the desktop's own
//! signing and commit/reveal code.
//!
//! Builds [`MultisigAction`] straight from the Alpen crates and hands it to the generic
//! signing/broadcast utilities, which operate on an opaque SSZ `action_hex`.
//!
//! Covered:
//! - Defcon 3 stays queued until its configured depth elapses, then activates — at exactly the
//!   activation height, not one block earlier.
//! - The Defcon 1 signing message renders exactly the four canonical lines, with no details
//!   block.
//! - A Defcon 3 cancelled by the council while queued leaves the queue and never activates the
//!   safe harbor, even past the height it would have activated at.
//!
//! Defcon 1 activating in its reveal block is covered by `e2e_safe_harbor_address.rs` and
//! `e2e_council_rotation.rs`, which both fire one.

use bitcoin::Network;
use std::process::Command;

use alpen_multisig_e2e_tests::fixtures::{
    administration_init_config, decode_administration_subproto, decode_bridge_subproto,
    defcon3_confirmation_depth, parse_admin_section, strata_security_council_admin_ids,
    SignerUpdateEnactedFixture, DEMO_COSIGN_MNEMONIC, FAST_ENACTMENT,
};
use alpen_multisig_e2e_tests::test_harness::{AsmTestHarness, AsmTestHarnessBuilder};
use bitcoin::key::UntweakedKeypair;
use bitcoin::secp256k1::Secp256k1;
use bitcoin::Amount;
use bitcoind_async_client::traits::Reader;
use rand::rngs::OsRng;
use ssz::Encode;
use strata_asm_admin_types::Role;
use strata_asm_txs_admin::actions::updates::{Defcon1Update, Defcon3Update};
use strata_asm_txs_admin::actions::{CancelAction, MultisigAction, UpdateAction};
use strata_asm_txs_admin::signing_message::SigningMessage;

use desktop_app::domain::signer_id::SignerId;
use desktop_app::infrastructure::broadcast_tx::SignatureFile;
use desktop_app::infrastructure::{broadcast_tx, signing};

fn anyhow_string<T>(r: Result<T, String>) -> anyhow::Result<T> {
    r.map_err(|e| anyhow::anyhow!(e))
}

/// Defcon 3 is the delayed lever: queued on reveal, applied only once its configured
/// confirmation depth has elapsed.
#[tokio::test(flavor = "multi_thread")]
async fn e2e_defcon3_activates_safe_harbor_only_after_its_depth() {
    if Command::new("bitcoind").arg("--version").output().is_err() {
        eprintln!("Skipping e2e_defcon3_activates_safe_harbor_only_after_its_depth: bitcoind is not available in PATH");
        return;
    }
    run_defcon3(&FAST_ENACTMENT)
        .await
        .expect("defcon 3 activates the safe harbor after its confirmation depth");
}

/// A Defcon 3 cancelled by the council while it sits in the queue must never activate the safe
/// harbor, even once the chain passes the height it would have activated at (Constraint 3).
#[tokio::test(flavor = "multi_thread")]
async fn e2e_defcon3_canceled_never_activates_the_safe_harbor() {
    if Command::new("bitcoind").arg("--version").output().is_err() {
        eprintln!("Skipping e2e_defcon3_canceled_never_activates_the_safe_harbor: bitcoind is not available in PATH");
        return;
    }
    run_defcon3_canceled(&FAST_ENACTMENT)
        .await
        .expect("a cancelled defcon 3 never activates the safe harbor");
}

/// The signer sees exactly these five lines, the network among them. Defcon 1 carries no
/// payload, so the rendered message must have no `Action Details:` block at all — a signer who
/// sees one is looking at a different action.
#[test]
fn defcon1_signing_message_renders_the_five_canonical_lines() {
    let action = MultisigAction::Update(UpdateAction::Defcon1(Defcon1Update));

    let message = SigningMessage::for_action(&action, 1, Network::Regtest);

    assert_eq!(
        message.as_str(),
        "Strata ASM Administration v1\n\
         Network: regtest\n\
         Action: Defcon 1\n\
         Authorized By: Strata Security Council\n\
         Sequence: 1",
    );
    assert!(
        !message.as_str().contains("Action Details:"),
        "Defcon 1 carries no payload, so it must render without a details block"
    );
}

async fn run_defcon3(fixture: &SignerUpdateEnactedFixture) -> anyhow::Result<()> {
    let admin_section = parse_admin_section(fixture.admin_section_json);
    let depth = defcon3_confirmation_depth(&admin_section) as u64;
    anyhow::ensure!(
        depth > 0,
        "the fixture must configure a non-zero defcon3 depth: at 0 there is no queued window"
    );
    let harness = AsmTestHarnessBuilder::default()
        .with_admin_config(administration_init_config(&admin_section))
        .build()
        .await?;

    let action = MultisigAction::Update(UpdateAction::Defcon3(Defcon3Update));
    let reveal_height =
        submit_council_action(&harness, fixture, &admin_section, &action, fixture.seq_no).await?;
    // `process_queued` drains at `activation_height <= tip`, and the activation height is the
    // reveal height plus the depth.
    let activation_height = reveal_height + depth;

    // One block short of activation: still queued, harbor still off.
    harness.mine_to(activation_height - 1).await?;
    anyhow::ensure!(
        queued_defcon3(&harness)?.is_some(),
        "Defcon 3 must sit in the admin queue until its activation height"
    );
    anyhow::ensure!(
        !bridge_safe_harbor_activated(&harness)?,
        "safe harbor must stay deactivated while Defcon 3 is queued"
    );

    harness.mine_to(activation_height).await?;
    anyhow::ensure!(
        queued_defcon3(&harness)?.is_none(),
        "Defcon 3 must leave the queue at its activation height"
    );
    anyhow::ensure!(
        bridge_safe_harbor_activated(&harness)?,
        "Defcon 3 must activate the safe harbor at its activation height"
    );

    Ok(())
}

async fn run_defcon3_canceled(fixture: &SignerUpdateEnactedFixture) -> anyhow::Result<()> {
    let admin_section = parse_admin_section(fixture.admin_section_json);
    let depth = defcon3_confirmation_depth(&admin_section) as u64;
    anyhow::ensure!(
        depth > 0,
        "the fixture must configure a non-zero defcon3 depth: at 0 there is no window to cancel in"
    );

    let harness = AsmTestHarnessBuilder::default()
        .with_admin_config(administration_init_config(&admin_section))
        .build()
        .await?;
    anyhow::ensure!(
        !bridge_safe_harbor_activated(&harness)?,
        "safe harbor must start deactivated"
    );

    // 1 — queue a Defcon 3.
    let action = MultisigAction::Update(UpdateAction::Defcon3(Defcon3Update));
    let reveal_height =
        submit_council_action(&harness, fixture, &admin_section, &action, fixture.seq_no).await?;
    // `process_queued` drains at `activation_height <= tip`, and the activation height is the
    // reveal height plus the depth.
    let activation_height = reveal_height + depth;

    let (queued_id, queued_action) = queued_defcon3(&harness)?.ok_or_else(|| {
        anyhow::anyhow!("Defcon 3 must sit in the admin queue before its depth elapses")
    })?;
    anyhow::ensure!(
        !bridge_safe_harbor_activated(&harness)?,
        "safe harbor must stay off while the Defcon 3 is queued"
    );

    // 2 — cancel it, signed by the same council.
    //
    // A cancel's authorizing role is the role of the update it cancels, so a Defcon 3 cancel is a
    // council action. Upstream consumed the council seqno when it *accepted* the Defcon 3 at the
    // reveal — not when the queued entry matures — so the next valid seqno is `+ 1`.
    //
    // The queued `UpdateAction` is embedded verbatim rather than reconstructed: the upstream
    // handler resolves the role from it and checks it for equality against the queue entry.
    let cancel = MultisigAction::Cancel(CancelAction::new(queued_id, queued_action));
    let cancel_height = submit_council_action(
        &harness,
        fixture,
        &admin_section,
        &cancel,
        fixture.seq_no + 1,
    )
    .await?;
    anyhow::ensure!(
        cancel_height < activation_height,
        "the cancel must land inside the window (landed at {cancel_height}, activation {activation_height}); \
         at or past it upstream rejects it as UnknownAction and the queue would be empty because the update enacted"
    );

    // A cancel has depth 0, so the entry is gone in the cancel's own reveal block.
    anyhow::ensure!(
        queued_defcon3(&harness)?.is_none(),
        "the cancel must remove the Defcon 3 from the queue"
    );
    anyhow::ensure!(
        !bridge_safe_harbor_activated(&harness)?,
        "the cancel must not activate the harbor it removed"
    );

    // 3 — take the tip past the height the Defcon 3 would have activated at. Measured, not
    // assumed.
    harness.mine_to(activation_height + 1).await?;

    // 4 — Constraint 3: leaving the queue is not evidence of enactment.
    anyhow::ensure!(
        queued_defcon3(&harness)?.is_none(),
        "the queue must stay empty past the activation height"
    );
    anyhow::ensure!(
        !bridge_safe_harbor_activated(&harness)?,
        "a cancelled Defcon 3 must never activate the safe harbor"
    );

    // Both actions were accepted by the council, not silently dropped. Never `==`: the council
    // may accept further actions, exactly as Constraint 2 says. `last > fixture.seq_no` is
    // `last >= fixture.seq_no + 1` without tripping clippy's `int_plus_one` lint.
    let last = council_last_seqno(&harness)?;
    anyhow::ensure!(
        last > fixture.seq_no,
        "the council seqno must have consumed the cancel (is {last})"
    );

    Ok(())
}

/// The single queued Defcon 3, if any — its `UpdateId` and the entry's `UpdateAction`.
///
/// Asserts that at most one Defcon 3 is queued: two are byte-identical, and the contract records
/// that as a recorded ambiguity rather than defining resolution order.
fn queued_defcon3(harness: &AsmTestHarness) -> anyhow::Result<Option<(u32, UpdateAction)>> {
    let (_, asm_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present"))?;
    let admin = decode_administration_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("admin section missing"))?;

    let mut matches = admin
        .queued()
        .iter()
        .filter(|q| matches!(q.action(), UpdateAction::Defcon3(_)));
    let first = matches.next();
    anyhow::ensure!(
        matches.next().is_none(),
        "at most one Defcon 3 is expected to be queued at a time"
    );

    Ok(first.map(|q| (*q.id(), q.action().clone())))
}

/// Sign `action` at `seq_no` with both security-council keys, drive it through commit → reveal,
/// and return the height of the block the reveal landed in.
///
/// The height is returned rather than counted by the caller: this function mines one block for the
/// commit and then up to ten until the reveal confirms, so any arithmetic done from a caller's
/// guess about the tip is a race.
async fn submit_council_action(
    harness: &AsmTestHarness,
    fixture: &SignerUpdateEnactedFixture,
    admin_section: &serde_json::Value,
    action: &MultisigAction,
    seq_no: u64,
) -> anyhow::Result<u64> {
    let passphrase = fixture.passphrase;
    let path = format!("{}/0", fixture.derivation_path_prefix);

    // The fixture gives the council the same two keys as the administrator, so the demo
    // mnemonic pair can reach the council threshold of 2.
    let council_keys = strata_security_council_admin_ids(admin_section);
    let a_hex = anyhow_string(signing::list_mnemonic_addresses(
        fixture.mnemonic,
        passphrase,
        1,
    ))?[0]
        .public_key_hex
        .clone();
    let b_hex = anyhow_string(signing::list_mnemonic_addresses(
        DEMO_COSIGN_MNEMONIC,
        passphrase,
        1,
    ))?[0]
        .public_key_hex
        .clone();
    let council_signers: Vec<_> = council_keys
        .iter()
        .map(|id| SignerId::from_admin_id(id))
        .collect();
    anyhow::ensure!(
        council_signers
            == vec![
                SignerId::from_pubkey_hex(&a_hex),
                SignerId::from_pubkey_hex(&b_hex)
            ],
        "fixture strata_security_council signers must match the demo mnemonics"
    );

    let action_hex = hex::encode(action.as_ssz_bytes());
    let sighash = anyhow_string(signing::compute_sighash(
        seq_no,
        &action_hex,
        bitcoin::Network::Regtest,
    ))?;
    let sig_a = anyhow_string(signing::sign_with_mnemonic_path(
        fixture.mnemonic,
        passphrase,
        &path,
        &sighash.sighash_hex,
    ))?;
    let sig_b = anyhow_string(signing::sign_with_mnemonic_path(
        DEMO_COSIGN_MNEMONIC,
        passphrase,
        &path,
        &sighash.sighash_hex,
    ))?;
    let proposal_sigs = vec![
        SignatureFile {
            signer_pubkey: a_hex,
            signature_hex: sig_a.signature_hex,
        },
        SignatureFile {
            signer_pubkey: b_hex,
            signature_hex: sig_b.signature_hex,
        },
    ];

    let sighash_bytes: [u8; 32] = hex::decode(&sighash.sighash_hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("sighash_hex must be 32 bytes"))?;
    let payload_bytes = anyhow_string(broadcast_tx::build_signed_payload_bytes(
        seq_no,
        &action_hex,
        &proposal_sigs,
        &council_keys,
        &sighash_bytes,
    ))?;

    let secp = Secp256k1::new();
    let envelope_keypair = UntweakedKeypair::new(&secp, &mut OsRng);
    let change_keypair = UntweakedKeypair::new(&secp, &mut OsRng);
    let change_pubkey = bitcoin::CompressedPublicKey::from_private_key(
        &secp,
        &bitcoin::PrivateKey::new(change_keypair.secret_key(), bitcoin::Network::Regtest),
    )
    .expect("valid compressed public key");
    let change_spk =
        bitcoin::Address::p2wpkh(&change_pubkey, bitcoin::Network::Regtest).script_pubkey();
    let reveal = anyhow_string(broadcast_tx::Reveal::new(
        &envelope_keypair,
        &payload_bytes,
        bitcoin::Network::Regtest,
        &action_hex,
        harness.asm_params.magic,
        change_spk,
    ))?;
    let rate = desktop_app::domain::fee_rate::FeeRate::new(2_000, 1_000)?;
    let amount = anyhow_string(reveal.commit_amount(rate))?;

    let commit_txid: bitcoin::Txid = harness
        .bitcoind
        .client
        .send_to_address(&reveal.commit_address, Amount::from_sat(amount))?
        .0
        .parse()?;
    let commit_tx = harness
        .client
        .get_raw_transaction_verbosity_zero(&commit_txid)
        .await?
        .0;
    let _ = harness.mine_block(None).await?;

    let reveal_tx = anyhow_string(reveal.sign(&envelope_keypair, &commit_tx))?;

    let reveal_block_hash = harness.submit_and_mine_tx(&reveal_tx).await?;
    let reveal_height = harness.client.get_block_height(&reveal_block_hash).await?;

    Ok(reveal_height)
}

fn bridge_safe_harbor_activated(harness: &AsmTestHarness) -> anyhow::Result<bool> {
    let (_, asm_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present"))?;
    let bridge = decode_bridge_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("bridge section missing"))?;
    Ok(bridge.safe_harbor().is_activated())
}

fn council_last_seqno(harness: &AsmTestHarness) -> anyhow::Result<u64> {
    let (_, asm_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present"))?;
    let admin = decode_administration_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("admin section missing"))?;
    Ok(admin
        .authority(Role::StrataSecurityCouncil)
        .ok_or_else(|| anyhow::anyhow!("security council authority missing"))?
        .last_seqno())
}

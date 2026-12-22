//! E2E: OlStfVk update — queued on reveal, enacted after confirmation depth.
//!
//! Mirrors `test_asm_predicate_update_emits_log` from the ASM test suite but
//! drives the full desktop-app path: action_codec → signing → broadcast_tx → harness.
//!
//! Flow (OlStfVk, StrataAdmin, threshold = 2):
//!   1. Encode a `VkUpdate { authority: StrataAdmin, type_id: 1 (AlwaysAccept) }` via
//!      `action_codec` — this produces an `OlStfVkUpdate` SSZ payload.
//!   2. Sign the SPS-65 sighash with A and B (mnemonic indices 0 and 1).
//!   3. Build `SignedPayload` bytes and broadcast via commit + reveal.
//!   4. Assert the admin queue holds 1 entry after the reveal block confirms.
//!   5. Mine `ol_stf_vk_update` confirmation_depth + 1 blocks.
//!   6. Assert the queue is empty — the VK update has been enacted/relayed to
//!      the checkpoint subprotocol.
//!   7. Assert the checkpoint subprotocol queued the rotation to `PredicateTypeId::AlwaysAccept`.
//!      It becomes the active predicate only when a verified checkpoint passes the enactment
//!      height, and this chain carries no checkpoints, so the active one must not move.

#![allow(
    unused_crate_dependencies,
    reason = "test dependencies shared across test suite"
)]

use std::process::Command;

use alpen_multisig_e2e_tests::fixtures::{
    administration_init_config, assert_mnemonic_matches_strata_admin_keys,
    decode_administration_subproto, decode_checkpoint_subproto, ol_stf_vk_confirmation_depth,
    parse_admin_section, strata_admin_admin_ids, SignerUpdateEnactedFixture, DEMO_COSIGN_MNEMONIC,
    FAST_ENACTMENT,
};
use alpen_multisig_e2e_tests::test_harness::AsmTestHarnessBuilder;
use bitcoin::key::UntweakedKeypair;
use bitcoin::secp256k1::Secp256k1;
use bitcoin::Amount;
use bitcoind_async_client::traits::{Reader, Wallet};
use rand::rngs::OsRng;
use strata_predicate::PredicateTypeId;

use desktop_app::domain::action::{Action, VkUpdate};
use desktop_app::domain::authority::Authority;
use desktop_app::domain::proposal::ProposalSignature;
use desktop_app::infrastructure::{action_codec, broadcast_tx, signing};

fn anyhow_string<T>(r: Result<T, String>) -> anyhow::Result<T> {
    r.map_err(|e| anyhow::anyhow!(e))
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_ol_stf_vk_update_queued_then_enacted() {
    if Command::new("bitcoind").arg("--version").output().is_err() {
        eprintln!("Skipping e2e_ol_stf_vk_update_queued_then_enacted: bitcoind not in PATH");
        return;
    }
    run_ol_stf_vk_update_enacted(&FAST_ENACTMENT)
        .await
        .expect("OlStfVk update: queued then enacted");
}

async fn run_ol_stf_vk_update_enacted(fixture: &SignerUpdateEnactedFixture) -> anyhow::Result<()> {
    let mnemonic = fixture.mnemonic;
    let passphrase = fixture.passphrase;
    let path_prefix = fixture.derivation_path_prefix;
    let seq_no = fixture.seq_no;

    let addrs = anyhow_string(signing::list_mnemonic_addresses(mnemonic, passphrase, 1))?;
    let cosign_addrs = anyhow_string(signing::list_mnemonic_addresses(
        DEMO_COSIGN_MNEMONIC,
        passphrase,
        1,
    ))?;
    let a_hex = addrs[0].public_key_hex.clone();
    let b_hex = cosign_addrs[0].public_key_hex.clone();

    let admin_section = parse_admin_section(fixture.admin_section_json);
    assert_mnemonic_matches_strata_admin_keys(&a_hex, &b_hex, &admin_section, path_prefix);

    let admin_cfg = administration_init_config(&admin_section);
    let confirmation_depth = ol_stf_vk_confirmation_depth(&admin_section);

    let harness = AsmTestHarnessBuilder::default()
        .with_admin_config(admin_cfg)
        .build()
        .await?;

    // The harness draws the genesis checkpoint predicate at random, so the test compares
    // against what genesis holds rather than against a fixed type.
    let (_, genesis_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present after genesis"))?;
    let genesis_predicate = decode_checkpoint_subproto(&genesis_state)
        .ok_or_else(|| anyhow::anyhow!("checkpoint section missing at genesis"))?
        .checkpoint_predicate()
        .clone();

    // Build an OlStfVk update with the AlwaysAccept predicate (type_id=1, no condition bytes).
    let action = Action::VkUpdate(VkUpdate {
        authority: Authority::StrataAdmin,
        type_id: 1, // AlwaysAccept
        condition: vec![],
    });
    let action_hex = action_codec::encode_hex(&action)?;

    // Sign with A and B (StrataAdmin requires threshold = 2).
    let sighash = anyhow_string(signing::compute_sighash(
        seq_no,
        &action_hex,
        bitcoin::Network::Regtest,
    ))?;
    let path_a = format!("{path_prefix}/0");
    let path_b = format!("{path_prefix}/0");
    let sig_a = anyhow_string(signing::sign_with_mnemonic_path(
        mnemonic,
        passphrase,
        &path_a,
        &sighash.sighash_hex,
    ))?;
    let sig_b = anyhow_string(signing::sign_with_mnemonic_path(
        DEMO_COSIGN_MNEMONIC,
        passphrase,
        &path_b,
        &sighash.sighash_hex,
    ))?;
    assert_eq!(
        sig_a.public_key_hex, a_hex,
        "A key derivation/signing mismatch"
    );
    assert_eq!(
        sig_b.public_key_hex, b_hex,
        "B key derivation/signing mismatch"
    );

    let proposal_sigs = vec![
        ProposalSignature {
            signer_pubkey: a_hex.clone(),
            signature_hex: sig_a.signature_hex,
        },
        ProposalSignature {
            signer_pubkey: b_hex.clone(),
            signature_hex: sig_b.signature_hex,
        },
    ];
    let sighash_bytes: [u8; 32] = hex::decode(&sighash.sighash_hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("sighash must be 32 bytes"))?;
    let json_keys = strata_admin_admin_ids(&admin_section);
    let payload_bytes = anyhow_string(broadcast_tx::build_signed_payload_bytes(
        seq_no,
        &action_hex,
        &proposal_sigs,
        &json_keys,
        &sighash_bytes,
    ))?;

    // Derive commit address and build the reveal tx.
    let secp = Secp256k1::new();
    let envelope_keypair = UntweakedKeypair::new(&secp, &mut OsRng);
    let change_addr: bitcoin::Address = harness.client.get_new_address().await?;
    let change_spk = change_addr.script_pubkey();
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

    let commit_txid_str = harness
        .bitcoind
        .client
        .send_to_address(&reveal.commit_address, Amount::from_sat(amount))?
        .0;
    let commit_txid: bitcoin::Txid = commit_txid_str.parse()?;
    let commit_tx = harness
        .client
        .get_raw_transaction_verbosity_zero(&commit_txid)
        .await?
        .0;

    // Mine the commit block before broadcasting the reveal.
    let _ = harness.mine_block(None).await?;

    let reveal_tx = anyhow_string(reveal.sign(&envelope_keypair, &commit_tx))?;

    let _ = harness.submit_and_mine_tx(&reveal_tx).await?;

    // After the reveal confirms: the VK update should be queued, not yet enacted.
    let (_, asm_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present after reveal"))?;
    let admin = decode_administration_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("admin section missing after reveal"))?;
    anyhow::ensure!(
        admin.queued().len() == 1,
        "VK update must be queued after reveal (got {} queued items)",
        admin.queued().len()
    );

    // Mine past activation_height = reveal_height + confirmation_depth.
    let _ = harness.mine_blocks(confirmation_depth as usize + 1).await?;

    // After activation: the queue must be empty — update relayed to checkpoint.
    let (_, asm_state) = harness
        .get_latest_asm_state()?
        .ok_or_else(|| anyhow::anyhow!("ASM state must be present after activation"))?;
    let admin = decode_administration_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("admin section missing after activation"))?;
    anyhow::ensure!(
        admin.queued().is_empty(),
        "VK update must be enacted (queue empty) after confirmation depth (got {} queued items)",
        admin.queued().len()
    );

    // Verify the checkpoint subprotocol received the rotation: queued as a pending transition,
    // while the active predicate stays put until a checkpoint passes the boundary.
    let checkpoint = decode_checkpoint_subproto(&asm_state)
        .ok_or_else(|| anyhow::anyhow!("checkpoint section missing after activation"))?;
    let pending: Vec<_> = checkpoint
        .pending_transitions()
        .iter()
        .map(|t| PredicateTypeId::try_from(t.predicate().id()).ok())
        .collect();
    anyhow::ensure!(
        pending == vec![Some(PredicateTypeId::AlwaysAccept)],
        "the rotation to AlwaysAccept must be queued in the checkpoint state (got {pending:?})"
    );
    anyhow::ensure!(
        checkpoint.checkpoint_predicate() == &genesis_predicate,
        "no checkpoint has passed the boundary, so the active predicate must not have moved"
    );

    Ok(())
}

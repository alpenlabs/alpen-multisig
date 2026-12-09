//! Manual and online proposal handling against one Bitcoin chain and ASM history.

mod commands;
mod regtest;

use std::sync::{Arc, RwLock};

use alpen_multisig_e2e_tests::fixtures::{
    decode_administration_subproto, DEMO_COSIGN_MNEMONIC, FAST_ENACTMENT,
};
use anyhow::{Context, Result};
use desktop_app::application::{
    orchestrator_client::OrchestratorClient, pending_reveals, proposals,
    wallet_session::WalletSession,
};
use desktop_app::domain::proposal::{Proposal, ProvisionalStatus};
use desktop_app::domain::sequence_number::SequenceNumberInput;
use desktop_app::domain::signer_id::SignerId;
use desktop_app::infrastructure::{
    action_codec,
    admin_wallet::EnvelopeKeyCache,
    asm_proposal_state::ProposalState,
    node_config_store::{ConnectionMode, NodeConfig, NodeConfigState},
    signing,
};
use serde::Deserialize;
use strata_asm_admin_types::Role;
use strata_asm_proto_admin::AdministrationSubprotoState;
use tauri::Manager;

use commands::proposal_state::{self, CollectedSigners, Operation};
use regtest::{login, signature, update_hex, Regtest, ADDED_SIGNER};

const BURIAL_DEPTH: u64 = 6;

fn node_state(url: &str) -> tauri::App<tauri::test::MockRuntime> {
    let app = tauri::test::mock_app();
    app.manage(NodeConfigState(Arc::new(RwLock::new(NodeConfig {
        mode: ConnectionMode::Custom,
        custom_strata_rpc_url: Some(url.into()),
        custom_btc_rpc_url: Some("http://127.0.0.1:0".into()),
        custom_electrum_url: Some("tcp://127.0.0.1:0".into()),
        ..Default::default()
    }))));

    app
}

fn admin_state(regtest: &Regtest) -> Result<AdministrationSubprotoState> {
    let (_, anchor) = regtest.chain.get_latest_asm_state()?.context("ASM tip")?;

    decode_administration_subproto(&anchor).context("administration state")
}

fn signer_set(admin: &AdministrationSubprotoState) -> Vec<[u8; 20]> {
    admin
        .authority(Role::StrataAdministrator)
        .unwrap()
        .config()
        .signers()
        .iter()
        .map(|signer| signer.to_byte_array())
        .collect()
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ManualCancel {
    action_hex: String,
    seq_no: u64,
}

async fn build_cancel(url: &str, target: &Proposal) -> Result<ManualCancel> {
    let app = node_state(url);
    let result = commands::action_builder::build_cancel_action_hex(
        target.action_hex.clone(),
        SequenceNumberInput::Number(target.seq_no),
        app.state(),
    )
    .await
    .map_err(anyhow::Error::msg)?;

    Ok(serde_json::from_value(serde_json::to_value(result)?)?)
}

// Exercise the same command entry points as Sign and Send on the manual screen.
async fn sign_on_screen(
    app: &tauri::App<tauri::test::MockRuntime>,
    action: &str,
    number: u64,
) -> Result<signing::SignatureResult, String> {
    let digest = signing::compute_sighash(number, action, bitcoin::Network::Regtest)?;
    let context = serde_json::from_value(serde_json::json!({
        "seqno": number, "actionHex": action, "collected": {"signerKeys": []}
    }))
    .unwrap();

    commands::signing::sign_with_mnemonic_path(
        FAST_ENACTMENT.mnemonic.into(),
        None,
        format!("{}/0", FAST_ENACTMENT.derivation_path_prefix),
        digest.sighash_hex,
        context,
        app.state(),
    )
    .await
}

async fn send_on_screen(
    app: &tauri::App<tauri::test::MockRuntime>,
    action: &str,
    number: u64,
) -> Result<commands::proposals::BroadcastResultDto, String> {
    use commands::proposals::{BroadcastManualInput, BroadcastManualSignature};
    let session = WalletSession::empty();
    session
        .init_from_mnemonic(FAST_ENACTMENT.mnemonic, None, bitcoin::Network::Regtest)
        .await
        .unwrap();
    app.manage(session);
    app.manage(pending_reveals::new());
    app.manage(EnvelopeKeyCache::default());
    let signatures = [FAST_ENACTMENT.mnemonic, DEMO_COSIGN_MNEMONIC]
        .into_iter()
        .map(|mnemonic| {
            let signed = signature(mnemonic, number, action);
            BroadcastManualSignature {
                signer_pubkey: signed.signer_pubkey,
                signature_hex: signed.signature_hex,
            }
        })
        .collect();
    let input = BroadcastManualInput {
        action_hex: action.into(),
        seq_no: number,
        authority: "strata_admin".into(),
        signatures,
        required_signatures: Some(2),
        fee_rate_sat_per_kvb: 5_000,
    };

    commands::proposals::proposals_broadcast_manual(
        input,
        app.state(),
        app.state(),
        app.state(),
        app.state(),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_update_can_be_canceled_online() -> Result<()> {
    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let original_signers = signer_set(&admin_state(&regtest)?);
    let target = regtest.manual_update().await?;
    let admin = admin_state(&regtest)?;
    let [entry] = admin.queued() else {
        anyhow::bail!("expected one queued update")
    };
    let activation = u64::from(entry.activation_height());
    assert_eq!(target.status, "approved");
    assert_eq!(target.signatures.len(), 1);
    assert_eq!(target.broadcast_status, "reveal_confirmed");
    assert_eq!(target.reveal_txid, None);
    assert_eq!(target.update_id_in_queue, Some(*entry.id()));
    assert_eq!(target.activation_height, Some(activation));
    let observed = proposal_state::observe(
        &regtest.asm_url,
        &target.action_hex,
        target.seq_no,
        &CollectedSigners::from(&target),
    )
    .await
    .map_err(anyhow::Error::msg)?;
    assert_eq!(
        observed.state,
        ProposalState::Queued {
            update_id: *entry.id()
        }
    );

    let number = regtest.creator.get_next_seq_no().await?;
    let cancel_hex =
        action_codec::encode_cancel_hex_for_target(&target.action_hex, u64::from(*entry.id()))?;
    let signed = signature(FAST_ENACTMENT.mnemonic, number, &cancel_hex);
    let app = node_state(&regtest.asm_url);
    let cancel = commands::proposals::proposals_create_cancel(
        commands::proposals::CreateCancelProposalInput {
            base_url: regtest.server.base_url.clone(),
            target_action_id: target.action_id.clone(),
            seq_no: number,
            action_hex: cancel_hex.clone(),
            signer_pubkey: signed.signer_pubkey,
            signature_hex: signed.signature_hex,
        },
        app.state(),
    )
    .await
    .map_err(anyhow::Error::msg)?;
    assert_eq!(cancel.status, "pending");
    let cosigner = login(&regtest.server.base_url, DEMO_COSIGN_MNEMONIC).await?;
    let approved = proposals::approve_action(
        &cosigner,
        &cancel.action_id,
        &signature(DEMO_COSIGN_MNEMONIC, number, &cancel_hex),
    )
    .await?;
    assert_eq!(approved.status, "approved");
    regtest.send_online(&approved).await?;
    let mined = regtest.chain.get_processed_height()?;
    assert!(mined < activation);

    for height in mined..mined + BURIAL_DEPTH {
        regtest.chain.mine_to(height).await?;
        let target = regtest.creator.get_proposal(&target.action_id).await?;
        assert_eq!(target.status, "approved", "at height {height}");
        assert!(
            matches!(target.provisional_status, Some(ProvisionalStatus::Canceled)),
            "at height {height}: {:?}",
            target.provisional_status
        );
    }

    regtest.chain.mine_to(mined + BURIAL_DEPTH).await?;
    let final_target = regtest.creator.get_proposal(&target.action_id).await?;
    assert_eq!(final_target.status, "canceled");
    assert!(final_target.provisional_status.is_none());
    regtest.chain.mine_to(activation + 1).await?;
    let admin = admin_state(&regtest)?;
    assert!(admin.queued().is_empty());
    assert_eq!(signer_set(&admin), original_signers);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_manual_cancels_expire_at_enactment() -> Result<()> {
    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let target = regtest.manual_update().await?;
    let first = build_cancel(&regtest.asm_url, &target).await?;
    let second = build_cancel(&regtest.asm_url, &target).await?;
    assert_eq!(first, second);
    let admin = admin_state(&regtest)?;
    let authority = admin.authority(Role::StrataAdministrator).unwrap();
    assert_eq!(first.seq_no, authority.last_seqno() + 1);
    let entry = &admin.queued()[0];
    assert_eq!(
        action_codec::decode_cancel_target_hex(&first.action_hex)?,
        Some((*entry.id(), target.action_hex))
    );
    regtest
        .chain
        .mine_to(u64::from(entry.activation_height()))
        .await?;
    let enacted = admin_state(&regtest)?;
    assert!(enacted.queued().is_empty());
    assert!(signer_set(&enacted).contains(&ADDED_SIGNER));

    let app = node_state(&regtest.asm_url);
    let refusal = "This update is no longer in the queue. Nothing to cancel.";
    assert_eq!(
        sign_on_screen(&app, &first.action_hex, first.seq_no)
            .await
            .unwrap_err(),
        refusal
    );
    assert_eq!(
        send_on_screen(&app, &first.action_hex, first.seq_no)
            .await
            .unwrap_err(),
        refusal
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_update_is_enacted_only_after_six_blocks() -> Result<()> {
    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let target = regtest.manual_update().await?;
    let activation = u64::from(admin_state(&regtest)?.queued()[0].activation_height());

    for height in activation..activation + BURIAL_DEPTH {
        regtest.chain.mine_to(height).await?;
        assert!(signer_set(&admin_state(&regtest)?).contains(&ADDED_SIGNER));
        let observed = regtest.creator.get_proposal(&target.action_id).await?;
        assert_eq!(observed.reveal_txid, None);
        assert_eq!(observed.status, "approved", "at height {height}");
        assert!(
            matches!(
                observed.provisional_status,
                Some(ProvisionalStatus::Enacted)
            ),
            "at height {height}: {:?}",
            observed.provisional_status
        );
    }

    regtest.chain.mine_to(activation + BURIAL_DEPTH).await?;
    let observed = regtest.creator.get_proposal(&target.action_id).await?;
    assert_eq!(observed.status, "enacted");
    assert!(observed.provisional_status.is_none());
    assert_eq!(observed.reveal_txid, None);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn different_update_supersedes_pending_only_after_six_blocks() -> Result<()> {
    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let target = regtest
        .create_pending(&update_hex(SignerId::from_program(ADDED_SIGNER))?)
        .await?;
    let other_signer = [0x24; 20];
    let other = update_hex(SignerId::from_program(other_signer))?;
    regtest
        .send_manual(
            &other,
            target.seq_no,
            signature(FAST_ENACTMENT.mnemonic, target.seq_no, &other),
        )
        .await?;
    let mined = regtest.chain.get_processed_height()?;

    for height in mined..mined + BURIAL_DEPTH {
        regtest.chain.mine_to(height).await?;
        let observed = regtest.creator.get_proposal(&target.action_id).await?;
        assert_eq!(observed.status, "pending", "at height {height}");
        assert!(
            matches!(
                observed.provisional_status,
                Some(ProvisionalStatus::Superseded)
            ),
            "at height {height}: {:?}",
            observed.provisional_status
        );
    }

    let admin = admin_state(&regtest)?;
    assert!(admin.queued().is_empty());
    assert!(signer_set(&admin).contains(&other_signer));
    assert!(!signer_set(&admin).contains(&ADDED_SIGNER));
    regtest.chain.mine_to(mined + BURIAL_DEPTH).await?;
    let observed = regtest.creator.get_proposal(&target.action_id).await?;
    assert_eq!(observed.status, "superseded");
    assert!(observed.provisional_status.is_none());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_asm_preserves_reads_and_refuses_sign_and_send() -> Result<()> {
    use commands::proposals::{
        proposals_get, proposals_list, GetProposalInput, ListProposalsInput,
    };

    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let target = regtest
        .create_pending(&update_hex(SignerId::from_program(ADDED_SIGNER))?)
        .await?;
    let base_url = &regtest.server.base_url;
    // Port zero cannot have a listening TCP server.
    let offline = "http://127.0.0.1:0";
    let app = node_state(offline);
    let rows = proposals_list(
        ListProposalsInput {
            base_url: base_url.clone(),
            status: None,
        },
        app.state(),
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let page = proposals_get(
        GetProposalInput {
            base_url: base_url.clone(),
            action_id: target.action_id.clone(),
        },
        app.state(),
    )
    .await
    .map_err(anyhow::Error::msg)?;

    let [row] = rows.as_slice() else {
        anyhow::bail!("expected one proposal in list")
    };
    for read in [row, &page] {
        assert_eq!(read.action_id, target.action_id);
        assert_eq!(read.status, target.status);
        assert_eq!(read.chain_state, Some(ProposalState::Unknown));
    }

    let refusal = "The ASM could not answer.";
    assert_eq!(
        sign_on_screen(&app, &target.action_hex, target.seq_no)
            .await
            .unwrap_err(),
        refusal
    );
    assert_eq!(
        send_on_screen(&app, &target.action_hex, target.seq_no)
            .await
            .unwrap_err(),
        refusal
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_number_beyond_the_asm_gap_allows_only_signing() -> Result<()> {
    let Some(regtest) = Regtest::start().await? else {
        return Ok(());
    };
    let admin = admin_state(&regtest)?;
    let last = admin
        .authority(Role::StrataAdministrator)
        .unwrap()
        .last_seqno();
    let boundary = last + u64::from(admin.max_seqno_gap().get());
    let action = update_hex(SignerId::from_program(ADDED_SIGNER))?;
    let signers = CollectedSigners {
        signer_keys: [FAST_ENACTMENT.mnemonic, DEMO_COSIGN_MNEMONIC]
            .map(|mnemonic| signature(mnemonic, boundary + 1, &action).signer_pubkey)
            .to_vec(),
        required_signatures: Some(2),
        ..Default::default()
    };
    proposal_state::require(
        &regtest.asm_url,
        &action,
        boundary,
        &signers,
        Operation::Send,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let observation = proposal_state::observe(&regtest.asm_url, &action, boundary + 1, &signers)
        .await
        .map_err(anyhow::Error::msg)?;
    assert_eq!(observation.state, ProposalState::TooEarly);
    let app = node_state(&regtest.asm_url);
    sign_on_screen(&app, &action, boundary + 1)
        .await
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        send_on_screen(&app, &action, boundary + 1)
            .await
            .unwrap_err(),
        "This sequence number is too early to send."
    );

    Ok(())
}

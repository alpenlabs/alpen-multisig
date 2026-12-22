use desktop_app::application::commit_funding::{AdminWalletCommitFunding, PairPreview};
use desktop_app::application::orchestrator_auth;
use desktop_app::application::orchestrator_client::{
    OrchestratorClient, OrchestratorError, ReportBroadcastProgressRequest,
};
use desktop_app::application::proposals;
use desktop_app::application::proposals::{BroadcastError, ProposalError};
use desktop_app::application::tx_broadcaster::TxBroadcaster;
use desktop_app::application::tx_settle::{Lookup, TrackedTx, TxLookup};
use desktop_app::application::wallet_session::WalletSession;
use desktop_app::domain::fee_rate::{FeeRate, FALLBACK_MIN_RELAY_SAT_PER_KVB};
use desktop_app::domain::proposal::{
    CancelProposalSummary, Proposal, ProposalSignature, Signature,
};
use desktop_app::infrastructure::admin_wallet::EnvelopeKeyCache;
use desktop_app::infrastructure::bitcoin_rpc::{BitcoinRpcClient, HttpBitcoinRpcClient};
use desktop_app::infrastructure::broadcast_env;
use desktop_app::infrastructure::electrum_broadcaster::ElectrumBroadcaster;
use desktop_app::infrastructure::node_broadcaster::NodeBroadcaster;
use desktop_app::infrastructure::node_config_store::NodeConfigState;
use desktop_app::infrastructure::orchestrator_client::HttpOrchestratorClient;
use desktop_app::infrastructure::rpc_timeout::RPC_TIMEOUT;
use desktop_app::infrastructure::tx_lookups::ElectrumTxLookup;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProposalInput {
    pub base_url: String,
    pub seq_no: u64,
    pub action_hex: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetNextSeqNoInput {
    pub base_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListProposalsInput {
    pub base_url: String,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetProposalInput {
    pub base_url: String,
    pub action_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveProposalInput {
    pub base_url: String,
    pub action_id: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCancelProposalInput {
    pub base_url: String,
    pub target_action_id: String,
    pub seq_no: u64,
    pub action_hex: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalSignatureDto {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelProposalSummaryDto {
    pub action_id: String,
    pub status: String,
    pub signatures: Vec<ProposalSignatureDto>,
    pub required_signatures: u16,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalDto {
    pub action_id: String,
    pub seq_no: u64,
    pub authority: String,
    pub status: String,
    pub required_signatures: u16,
    pub action_hex: String,
    pub action_type: String,
    pub title: Option<String>,
    pub signatures: Vec<ProposalSignatureDto>,
    pub broadcast_status: String,
    pub commit_txid: Option<String>,
    pub reveal_txid: Option<String>,
    pub broadcast_error: Option<String>,
    pub target_action_id: Option<String>,
    pub activation_height: Option<u64>,
    pub update_id_in_queue: Option<u32>,
    pub cancel_proposal: Option<CancelProposalSummaryDto>,
    pub is_cancelable: bool,
    pub broadcast_claim_stale: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    /// `None` from an orchestrator that predates #605.
    pub broadcast_attempts: Option<Vec<BroadcastAttemptDto>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastAttemptDto {
    pub broadcaster_pubkey: Option<String>,
    pub commit_txid: String,
    pub reveal_txid: String,
    pub created_at_ms: u64,
}

#[tauri::command]
pub async fn proposals_create_cancel(
    input: CreateCancelProposalInput,
) -> Result<ProposalDto, String> {
    let client = build_client(input.base_url)?;
    let signature = Signature {
        signer_pubkey: input.signer_pubkey,
        signature_hex: input.signature_hex,
    };
    let proposal = proposals::create_cancel_action(
        &client,
        &input.target_action_id,
        input.action_hex.as_str(),
        input.seq_no,
        &signature,
    )
    .await
    .map_err(map_proposal_error)?;
    Ok(map_proposal(proposal))
}

/// IPC payload for broadcast commands — Bitcoin RPC and operator key load from Tauri env (P-066).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastInput {
    pub base_url: String,
    pub action_id: String,
    pub preview: Option<PairPreview>,
    pub fee_rate_sat_per_kvb: u64,
    /// Send this signer's own pair beside another signer's pair in flight, instead of claiming
    /// the row (#605).
    #[serde(default)]
    pub additional_pair: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareBroadcastDto {
    pub action_id: String,
    #[serde(flatten)]
    pub preview: PairPreview,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastResultDto {
    pub action_id: String,
    pub proposal_status: String,
    pub broadcast_status: String,
    pub commit_txid: String,
    pub reveal_txid: String,
}

fn action_type_from_hex(target_action_id: &Option<String>, action_hex: &str) -> String {
    if matches!(
        desktop_app::infrastructure::action_codec::decode_cancel_target_hex(action_hex),
        Ok(Some(_))
    ) {
        return "cancel".to_string();
    }

    if target_action_id.is_some() {
        return "unknown".to_string();
    }

    let hex = action_hex.strip_prefix("0x").unwrap_or(action_hex);
    match desktop_app::infrastructure::action_codec::decode_hex(hex) {
        // A council rotation is the one multisig update whose target authority is not the
        // proposal's own (`MultisigUpdate.role`, see `domain/action.rs`). Collapsing every
        // `MultisigUpdate` to one string would hide that from the list, the detail view, the
        // sign header and the manual bundle (AC 5).
        Ok(desktop_app::domain::action::Action::MultisigUpdate(update)) => match update.role {
            desktop_app::domain::authority::Authority::SecurityCouncil => {
                "council_signer_update".to_string()
            }
            _ => "multisig_update".to_string(),
        },
        Ok(desktop_app::domain::action::Action::VkUpdate(_)) => "vk_update".to_string(),
        Ok(desktop_app::domain::action::Action::OperatorSetUpdate(_)) => {
            "operator_set_update".to_string()
        }
        Ok(desktop_app::domain::action::Action::SequencerKeyUpdate(_)) => {
            "sequencer_key_update".to_string()
        }
        Ok(desktop_app::domain::action::Action::SafeHarborAddressUpdate(_)) => {
            "safe_harbor_address_update".to_string()
        }
        Ok(desktop_app::domain::action::Action::Defcon1) => "defcon_1".to_string(),
        Ok(desktop_app::domain::action::Action::Defcon3) => "defcon_3".to_string(),
        Err(_) => "unknown".to_string(),
    }
}

fn map_signature(signature: ProposalSignature) -> ProposalSignatureDto {
    ProposalSignatureDto {
        signer_pubkey: signature.signer_pubkey,
        signature_hex: signature.signature_hex,
    }
}

fn map_cancel_summary(summary: CancelProposalSummary) -> CancelProposalSummaryDto {
    CancelProposalSummaryDto {
        action_id: summary.action_id,
        status: summary.status,
        signatures: summary.signatures.into_iter().map(map_signature).collect(),
        required_signatures: summary.required_signatures,
    }
}

fn map_proposal(proposal: Proposal) -> ProposalDto {
    let action_type = action_type_from_hex(&proposal.target_action_id, &proposal.action_hex);
    let created_at_ms = proposal.created_at as u64;
    let updated_at_ms = proposal.updated_at as u64;
    let expires_at_ms = proposal.expires_at.map(|ms| ms as u64);
    ProposalDto {
        action_id: proposal.action_id,
        seq_no: proposal.seq_no,
        authority: proposal.authority.as_str().to_string(),
        status: proposal.status,
        required_signatures: proposal.required_signatures,
        action_hex: proposal.action_hex,
        action_type,
        title: proposal.title,
        signatures: proposal.signatures.into_iter().map(map_signature).collect(),
        broadcast_status: proposal.broadcast_status,
        commit_txid: proposal.commit_txid,
        reveal_txid: proposal.reveal_txid,
        broadcast_error: proposal.broadcast_error,
        target_action_id: proposal.target_action_id,
        activation_height: proposal.activation_height,
        update_id_in_queue: proposal.update_id_in_queue,
        cancel_proposal: proposal.cancel_proposal.map(map_cancel_summary),
        is_cancelable: proposal.is_cancelable,
        broadcast_claim_stale: proposal.broadcast_claim_stale,
        created_at_ms,
        updated_at_ms,
        expires_at_ms,
        broadcast_attempts: proposal.broadcast_attempts.map(|attempts| {
            attempts
                .into_iter()
                .map(|attempt| BroadcastAttemptDto {
                    broadcaster_pubkey: attempt.broadcaster_pubkey,
                    commit_txid: attempt.commit_txid,
                    reveal_txid: attempt.reveal_txid,
                    created_at_ms: attempt.created_at.max(0) as u64,
                })
                .collect()
        }),
    }
}

fn build_client(base_url: String) -> Result<HttpOrchestratorClient, String> {
    orchestrator_auth::authenticated_client_for(&base_url)
}

#[cfg(test)]
mod map_proposal_tests {
    use super::{map_proposal, Proposal};

    fn backend_proposal(expires_at: Option<i64>) -> Proposal {
        let mut json = serde_json::json!({
            "action_id": "a1",
            "seq_no": 1,
            "authority": "strata_admin",
            "status": "pending",
            "required_signatures": 2,
            "action_hex": "00",
            "signatures": [],
            "broadcast_status": "not_broadcasted",
            "commit_txid": null,
            "reveal_txid": null,
            "broadcast_error": null,
            "target_action_id": null,
            "activation_height": null,
            "update_id_in_queue": null,
            "cancel_proposal": null,
            "created_at": 1_000,
            "updated_at": 1_000,
        });
        if let Some(ms) = expires_at {
            json["expires_at"] = ms.into();
        }
        serde_json::from_value(json).expect("backend proposal")
    }

    /// #551: the expiry shown is the one the backend enforces, not a desktop constant.
    #[test]
    fn expiry_is_the_backend_value() {
        let seven_days_ms = 7 * 24 * 3600 * 1000;
        let dto = map_proposal(backend_proposal(Some(1_000 + seven_days_ms)));
        assert_eq!(dto.expires_at_ms, Some(1_000 + seven_days_ms as u64));
    }

    #[test]
    fn a_backend_without_the_field_yields_no_expiry() {
        assert_eq!(map_proposal(backend_proposal(None)).expires_at_ms, None);
    }
}

#[cfg(test)]
mod wallet_session_state_tests {
    use super::proposals_broadcast;
    use desktop_app::application::wallet_session::WalletSession;
    use desktop_app::infrastructure::admin_wallet::EnvelopeKeyCache;
    use desktop_app::infrastructure::node_config_store::NodeConfigState;

    /// REGRESSION: proposals_broadcast must take WalletSession (not Arc<WalletService>).
    /// Phase 3.7 migrated managed state to WalletSession; a stale Arc<WalletService> param
    /// causes Tauri runtime error: "state not managed for field 'walletService'".
    #[test]
    #[allow(clippy::let_underscore_future)]
    fn proposals_broadcast_uses_wallet_session_state() {
        fn _check(
            input: super::BroadcastInput,
            s: tauri::State<'_, WalletSession>,
            nc: tauri::State<'_, NodeConfigState>,
            ec: tauri::State<'_, EnvelopeKeyCache>,
        ) {
            let _ = proposals_broadcast(input, s, nc, ec);
        }
    }
}

#[cfg(test)]
mod broadcast_error_code_tests {
    use super::{broadcast_error_code, map_broadcast_error};
    use desktop_app::application::orchestrator_client::OrchestratorError;
    use desktop_app::application::proposals::BroadcastError;

    /// BE-11: Orchestrator session expiry during broadcast (boundary=BEFORE).
    ///
    /// When the orchestrator returns 401 during the pre-broadcast proposal fetch,
    /// the error maps to code=OrchestratorUnauthorized with recovery=re-auth→retry.
    #[test]
    fn test_broadcast_error_orchestrator_unauthorized() {
        let error = BroadcastError::Orchestrator(OrchestratorError::Backend {
            status: 401,
            message: "unauthorized".to_string(),
        });
        let code = broadcast_error_code(&error);
        assert_eq!(code, "OrchestratorUnauthorized");
    }

    /// frontend parses in `deriveBroadcastError` — code `broadcast_unavailable` plus
    /// both raw tx hexes for the manual copy-paste escape hatch.
    #[test]
    fn all_broadcasters_failed_maps_to_broadcast_unavailable_with_hexes() {
        let error = BroadcastError::AllBroadcastersFailed {
            commit_tx_hex: "aa01".to_string(),
            reveal_tx_hex: "bb02".to_string(),
            errors: vec![
                ("Electrum".to_string(), "connection refused".to_string()),
                ("Bitcoin node".to_string(), "timeout".to_string()),
            ],
        };
        let parsed: serde_json::Value = serde_json::from_str(&map_broadcast_error(error)).unwrap();
        assert_eq!(parsed["code"], "broadcast_unavailable");
        assert_eq!(parsed["commitTxHex"], "aa01");
        assert_eq!(parsed["revealTxHex"], "bb02");
        let msg = parsed["message"].as_str().unwrap();
        assert!(msg.contains("Electrum: connection refused"), "{msg}");
        assert!(msg.contains("Bitcoin node: timeout"), "{msg}");
    }

    /// #516 IPC contract: a commit that was rejected, may be live, or is live without its
    /// reveal each has its own code, and none carries the tx hexes — the send-manually panel is
    /// only for a bundle no channel could reach.
    #[test]
    fn failed_commit_outcomes_map_to_their_own_codes_without_hexes() {
        let errors = || vec![("Bitcoin node".to_string(), "why".to_string())];
        let cases = [
            (
                BroadcastError::BroadcastRejected { errors: errors() },
                "broadcast_rejected",
            ),
            (
                BroadcastError::BroadcastUncertain {
                    commit_txid: "c0".to_string(),
                    errors: errors(),
                },
                "broadcast_uncertain",
            ),
            (
                BroadcastError::RevealNotBroadcast {
                    commit_txid: "c0".to_string(),
                    reveal_txid: "r0".to_string(),
                    errors: errors(),
                },
                "reveal_not_broadcast",
            ),
        ];
        for (error, code) in cases {
            let parsed: serde_json::Value =
                serde_json::from_str(&map_broadcast_error(error)).unwrap();
            assert_eq!(parsed["code"], code);
            assert!(parsed.get("commitTxHex").is_none() && parsed.get("revealTxHex").is_none());
            let msg = parsed["message"].as_str().unwrap();
            assert!(msg.contains("Bitcoin node: why"), "{msg}");
        }
    }
}

fn broadcast_error_code(error: &BroadcastError) -> &'static str {
    match error {
        BroadcastError::Orchestrator(OrchestratorError::Backend { status: 401, .. }) => {
            "OrchestratorUnauthorized"
        }
        BroadcastError::AllBroadcastersFailed { .. } => "broadcast_unavailable",
        BroadcastError::BroadcastRejected { .. } => "broadcast_rejected",
        BroadcastError::BroadcastUncertain { .. } => "broadcast_uncertain",
        BroadcastError::RevealNotBroadcast { .. } => "reveal_not_broadcast",
        BroadcastError::PairNotRegistered => "Unknown",
        BroadcastError::Setup(_) => "Unknown",
        BroadcastError::Orchestrator(_) => "Unknown",
    }
}

fn map_broadcast_error(error: BroadcastError) -> String {
    // Manual escape hatch (M3): this is the only error that carries extra payload —
    // the raw tx hexes the frontend needs for copy-paste manual broadcast.
    if let BroadcastError::AllBroadcastersFailed {
        commit_tx_hex,
        reveal_tx_hex,
        errors,
    } = &error
    {
        let errs = join_source_errors(errors);
        return serde_json::json!({
            "code": "broadcast_unavailable",
            "message": format!("No broadcast channel could be reached ({errs}), so nothing was sent. Copy and broadcast the transactions manually."),
            "commitTxHex": commit_tx_hex,
            "revealTxHex": reveal_tx_hex,
        })
        .to_string();
    }

    let code = broadcast_error_code(&error);
    let message = match &error {
        BroadcastError::Orchestrator(OrchestratorError::Backend { status: 401, .. }) => {
            "orchestrator session unauthorized (401). Re-authenticate on this screen and retry."
                .to_string()
        }
        // Handled by the early return above; kept non-panicking per backend standards.
        BroadcastError::AllBroadcastersFailed { .. } => "all broadcast channels failed".to_string(),
        // #516: the three outcomes of a failed commit broadcast, each with its own next step.
        BroadcastError::BroadcastRejected { errors } => format!(
            "The network rejected the commit ({}). Nothing was sent; you can retry the send.",
            join_source_errors(errors)
        ),
        BroadcastError::BroadcastUncertain {
            commit_txid,
            errors,
        } => format!(
            "The commit {commit_txid} may already be on the network: no broadcast channel confirmed or refused it ({}). Do not send again — check the proposal once the network has seen it.",
            join_source_errors(errors)
        ),
        BroadcastError::RevealNotBroadcast {
            commit_txid,
            errors,
            ..
        } => format!(
            "The commit {commit_txid} is on the network, but its reveal was not accepted ({}). Do not send again: a new send would fund a second commit.",
            join_source_errors(errors)
        ),
        BroadcastError::PairNotRegistered => {
            "This commit and reveal was not registered, because the proposal already tracks another pair. Nothing was broadcast."
                .to_string()
        }
        BroadcastError::Setup(msg) => msg.clone(),
        BroadcastError::Orchestrator(e) => e.to_string(),
    };
    serde_json::json!({ "code": code, "message": message }).to_string()
}

/// `source: message` for every broadcaster, as the IPC messages quote them.
fn join_source_errors(errors: &[(String, String)]) -> String {
    errors
        .iter()
        .map(|(name, msg)| format!("{name}: {msg}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_proposal_error(error: ProposalError) -> String {
    match error {
        ProposalError::Orchestrator(OrchestratorError::Backend { status: 401, .. }) => {
            "orchestrator session unauthorized (401). Re-authenticate on this screen and retry. If the backend restarted, start a fresh auth challenge.".to_string()
        }
        other => other.to_string(),
    }
}

fn serialize_wallet_error<E: serde::Serialize + std::fmt::Debug>(e: E) -> String {
    serde_json::to_string(&e).unwrap_or_else(|_| format!("{:?}", e))
}

#[tauri::command]
pub async fn proposals_get_next_seq_no(input: GetNextSeqNoInput) -> Result<u64, String> {
    let client = build_client(input.base_url)?;
    client
        .get_next_seq_no()
        .await
        .map_err(|e: OrchestratorError| e.to_string())
}

#[tauri::command]
pub async fn proposals_create(input: CreateProposalInput) -> Result<ProposalDto, String> {
    let client = build_client(input.base_url)?;
    let signature = Signature {
        signer_pubkey: input.signer_pubkey,
        signature_hex: input.signature_hex,
    };
    let proposal = proposals::create_update_action(
        &client,
        input.action_hex.as_str(),
        input.seq_no,
        &signature,
        input.title,
    )
    .await
    .map_err(map_proposal_error)?;
    Ok(map_proposal(proposal))
}

#[tauri::command]
pub async fn proposals_list(input: ListProposalsInput) -> Result<Vec<ProposalDto>, String> {
    let client = build_client(input.base_url)?;
    let proposals = proposals::list_proposals(&client, input.status.as_deref())
        .await
        .map_err(map_proposal_error)?;
    Ok(proposals.into_iter().map(map_proposal).collect())
}

#[tauri::command]
pub async fn proposals_get(input: GetProposalInput) -> Result<ProposalDto, String> {
    let client = build_client(input.base_url)?;
    let proposal = proposals::get_update_action(&client, &input.action_id)
        .await
        .map_err(map_proposal_error)?;
    Ok(map_proposal(proposal))
}

/// Pre-broadcast guard for a Cancel proposal: is its target action still queued on the ASM?
#[tauri::command]
pub async fn proposals_check_cancel_target_queued(input: GetProposalInput) -> Result<bool, String> {
    let client = build_client(input.base_url)?;
    proposals::get_cancel_target_status(&client, &input.action_id)
        .await
        .map_err(map_proposal_error)
}

#[tauri::command]
pub async fn proposals_approve(input: ApproveProposalInput) -> Result<ProposalDto, String> {
    let client = build_client(input.base_url)?;
    let signature = Signature {
        signer_pubkey: input.signer_pubkey,
        signature_hex: input.signature_hex,
    };
    let proposal = proposals::approve_action(&client, &input.action_id, &signature)
        .await
        .map_err(map_proposal_error)?;
    Ok(map_proposal(proposal))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportBroadcastInput {
    pub base_url: String,
    pub action_id: String,
    pub broadcast_status: String,
    pub commit_txid: Option<String>,
    pub reveal_txid: Option<String>,
    /// Optional proposal lifecycle status (e.g. "enacted"). Backend validates against ASM.
    pub proposal_status: Option<String>,
}

#[tauri::command]
pub async fn proposals_report_broadcast(
    input: ReportBroadcastInput,
) -> Result<ProposalDto, String> {
    let client = build_client(input.base_url)?;
    let proposal = client
        .report_broadcast_progress(
            &input.action_id,
            ReportBroadcastProgressRequest {
                broadcast_status: input.broadcast_status,
                proposal_status: input.proposal_status,
                commit_txid: input.commit_txid,
                reveal_txid: input.reveal_txid,
                broadcast_error: None,
            },
        )
        .await
        .map_err(|e| match e {
            OrchestratorError::Backend { status: 401, .. } => {
                "orchestrator session unauthorized (401). Re-authenticate and retry.".to_string()
            }
            other => other.to_string(),
        })?;
    Ok(map_proposal(proposal))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBroadcastStatusInput {
    pub commit_txid: Option<String>,
    pub reveal_txid: Option<String>,
    #[serde(default)]
    pub check_electrum: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBroadcastStatusResult {
    /// Derived from the Bitcoin node's confirmation counts.
    pub broadcast_status: String,
    pub commit_confirmations: Option<u32>,
    pub reveal_confirmations: Option<u32>,
    pub electrum_reveal_confirmed: bool,
}

/// Check commit/reveal TXIDs on Bitcoin and derive the correct broadcast status.
///
/// Bundle import also requests Electrum confirmation for the reveal.
#[tauri::command]
pub async fn proposals_resolve_broadcast_status(
    input: ResolveBroadcastStatusInput,
    node_config: tauri::State<'_, NodeConfigState>,
) -> Result<ResolveBroadcastStatusResult, String> {
    let cfg = node_config
        .0
        .read()
        .map_err(|e| format!("lock error: {e}"))?
        .clone();

    let btc_rpc =
        HttpBitcoinRpcClient::new(cfg.btc_rpc_url(), cfg.btc_rpc_user(), cfg.btc_rpc_pass());

    let (reveal_confs, electrum_reveal_confirmed) = if let Some(txid) = &input.reveal_txid {
        let check_electrum = async {
            if !input.check_electrum {
                return false;
            }

            let Ok(txid) = txid.parse() else {
                return false;
            };
            let reveal = TrackedTx { txid, tx: None };
            let electrum = ElectrumTxLookup::new(cfg.electrum_url());

            matches!(
                tokio::time::timeout(RPC_TIMEOUT, electrum.lookup(&reveal)).await,
                Ok(Lookup::Found { confirmed: true })
            )
        };
        let (depth, confirmed) =
            tokio::join!(btc_rpc.get_transaction_confirmations(txid), check_electrum);

        (depth.ok(), confirmed)
    } else {
        (None, false)
    };

    let commit_confs = if let Some(txid) = &input.commit_txid {
        btc_rpc.get_transaction_confirmations(txid).await.ok()
    } else {
        None
    };

    let broadcast_status = match (reveal_confs, commit_confs) {
        (Some(r), _) if r >= 1 => "reveal_confirmed",
        (Some(0), _) => "reveal_broadcasted",
        (None, Some(c)) if c >= 1 => "commit_confirmed",
        (None, Some(0)) => "commit_broadcasted",
        _ => "idle",
    };

    Ok(ResolveBroadcastStatusResult {
        broadcast_status: broadcast_status.to_string(),
        commit_confirmations: commit_confs,
        reveal_confirmations: reveal_confs,
        electrum_reveal_confirmed,
    })
}

#[tauri::command]
pub async fn proposals_prepare_broadcast(
    input: BroadcastInput,
    wallet_session: tauri::State<'_, WalletSession>,
    node_config: tauri::State<'_, NodeConfigState>,
    envelope_cache: tauri::State<'_, EnvelopeKeyCache>,
) -> Result<PrepareBroadcastDto, String> {
    let client = build_client(input.base_url)?;
    let cfg = node_config
        .0
        .read()
        .map_err(|e| format!("lock error: {e}"))?
        .clone();
    let env =
        broadcast_env::load_broadcast_env(&wallet_session, &cfg).map_err(|e| e.to_string())?;

    let fee_rate = FeeRate::new(input.fee_rate_sat_per_kvb, FALLBACK_MIN_RELAY_SAT_PER_KVB)
        .map_err(|e| e.to_string())?;

    let wallet = wallet_session
        .current_or_fallback()
        .map_err(serialize_wallet_error)?;
    let (address, amount) = proposals::prepare_broadcast_bundle(
        &client,
        &env.asm_rpc_url,
        env.network,
        &input.action_id,
        fee_rate,
        &envelope_cache,
        env.magic_bytes,
        wallet.preview_change_script().await,
    )
    .await
    .map_err(map_broadcast_error)?;

    wallet.sync().await.map_err(serialize_wallet_error)?;
    let fee = wallet.preview_commit_fee(&address, amount, fee_rate).await;
    let preview = PairPreview::new(&address, amount, fee, fee_rate, env.network, env.hw_device)
        .map_err(|error| error.to_string())?;

    Ok(PrepareBroadcastDto {
        action_id: input.action_id,
        preview,
    })
}

#[tauri::command]
pub async fn proposals_broadcast(
    input: BroadcastInput,
    wallet_session: tauri::State<'_, WalletSession>,
    node_config: tauri::State<'_, NodeConfigState>,
    envelope_cache: tauri::State<'_, EnvelopeKeyCache>,
) -> Result<BroadcastResultDto, String> {
    let wallet_service = wallet_session
        .current_or_fallback()
        .map_err(serialize_wallet_error)?;
    let client = std::sync::Arc::new(build_client(input.base_url)?);
    let cfg = node_config
        .0
        .read()
        .map_err(|e| format!("lock error: {e}"))?
        .clone();
    let env =
        broadcast_env::load_broadcast_env(&wallet_session, &cfg).map_err(|e| e.to_string())?;
    let btc_rpc: std::sync::Arc<dyn BitcoinRpcClient> = std::sync::Arc::new(
        HttpBitcoinRpcClient::new(&env.btc_rpc_url, &env.btc_rpc_user, &env.btc_rpc_pass),
    );
    let broadcasters = broadcaster_chain(cfg.electrum_url(), std::sync::Arc::clone(&btc_rpc));
    let commit_funding = AdminWalletCommitFunding {
        wallet_service: std::sync::Arc::clone(&wallet_service),
        preview: input
            .preview
            .ok_or("Review the transaction fees before sending")?,
        device: env.hw_device,
    };
    let reveal_change_address = wallet_service
        .reveal_change_address()
        .await
        .map_err(|e| e.to_string())?;
    let reveal_change_spk = reveal_change_address.script_pubkey();

    let fee_rate = FeeRate::new(input.fee_rate_sat_per_kvb, FALLBACK_MIN_RELAY_SAT_PER_KVB)
        .map_err(|e| e.to_string())?;

    // Submit synchronously — returns within seconds once both txs are broadcast.
    let mode = if input.additional_pair {
        proposals::SendMode::AdditionalPair
    } else {
        proposals::SendMode::Claim
    };
    let (commit_txid, reveal_txid) = proposals::submit_commit_then_reveal(
        client.as_ref(),
        &broadcasters,
        &env.asm_rpc_url,
        env.magic_bytes,
        env.network,
        &input.action_id,
        fee_rate,
        &commit_funding,
        reveal_change_spk,
        &envelope_cache,
        mode,
    )
    .await
    .map_err(map_broadcast_error)?;

    Ok(BroadcastResultDto {
        action_id: input.action_id,
        proposal_status: "approved".to_string(),
        broadcast_status: "reveal_broadcasted".to_string(),
        commit_txid,
        reveal_txid,
    })
}

/// Broadcaster chain: Electrum first (M3), then node fallback.
fn broadcaster_chain(
    electrum_url: &str,
    btc_rpc: std::sync::Arc<dyn BitcoinRpcClient>,
) -> Vec<std::sync::Arc<dyn TxBroadcaster>> {
    vec![
        std::sync::Arc::new(ElectrumBroadcaster::new(electrum_url)),
        std::sync::Arc::new(NodeBroadcaster::new(btc_rpc)),
    ]
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastManualInput {
    pub action_hex: String,
    pub seq_no: u64,
    pub authority: String,
    pub signatures: Vec<BroadcastManualSignature>,
    pub preview: Option<PairPreview>,
    pub fee_rate_sat_per_kvb: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastManualSignature {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

#[tauri::command]
pub async fn proposals_prepare_broadcast_manual(
    input: BroadcastManualInput,
    wallet_session: tauri::State<'_, WalletSession>,
    node_config: tauri::State<'_, NodeConfigState>,
    envelope_cache: tauri::State<'_, EnvelopeKeyCache>,
) -> Result<PrepareBroadcastDto, String> {
    let cfg = node_config
        .0
        .read()
        .map_err(|e| format!("lock error: {e}"))?
        .clone();
    let env =
        broadcast_env::load_broadcast_env(&wallet_session, &cfg).map_err(|e| e.to_string())?;

    let fee_rate = FeeRate::new(input.fee_rate_sat_per_kvb, FALLBACK_MIN_RELAY_SAT_PER_KVB)
        .map_err(|e| e.to_string())?;

    let signatures: Vec<Signature> = input
        .signatures
        .into_iter()
        .map(|s| Signature {
            signer_pubkey: s.signer_pubkey,
            signature_hex: s.signature_hex,
        })
        .collect();

    let wallet = wallet_session
        .current_or_fallback()
        .map_err(serialize_wallet_error)?;
    let (address, amount) = proposals::prepare_broadcast_manual(
        &env.asm_rpc_url,
        env.network,
        &input.action_hex,
        input.seq_no,
        &input.authority,
        &signatures,
        fee_rate,
        &envelope_cache,
        env.magic_bytes,
        wallet.preview_change_script().await,
    )
    .await
    .map_err(map_broadcast_error)?;

    wallet.sync().await.map_err(serialize_wallet_error)?;
    let fee = wallet.preview_commit_fee(&address, amount, fee_rate).await;
    let preview = PairPreview::new(&address, amount, fee, fee_rate, env.network, env.hw_device)
        .map_err(|error| error.to_string())?;

    Ok(PrepareBroadcastDto {
        action_id: format!(
            "manual-{}",
            &input.action_hex[..input.action_hex.len().min(16)]
        ),
        preview,
    })
}

#[tauri::command]
pub async fn proposals_broadcast_manual(
    input: BroadcastManualInput,
    wallet_session: tauri::State<'_, WalletSession>,
    node_config: tauri::State<'_, NodeConfigState>,
    envelope_cache: tauri::State<'_, EnvelopeKeyCache>,
) -> Result<BroadcastResultDto, String> {
    let wallet_service = wallet_session
        .current_or_fallback()
        .map_err(serialize_wallet_error)?;
    let cfg = node_config
        .0
        .read()
        .map_err(|e| format!("lock error: {e}"))?
        .clone();
    let env =
        broadcast_env::load_broadcast_env(&wallet_session, &cfg).map_err(|e| e.to_string())?;
    let btc_rpc: std::sync::Arc<dyn BitcoinRpcClient> = std::sync::Arc::new(
        HttpBitcoinRpcClient::new(&env.btc_rpc_url, &env.btc_rpc_user, &env.btc_rpc_pass),
    );
    let broadcasters = broadcaster_chain(cfg.electrum_url(), std::sync::Arc::clone(&btc_rpc));
    let commit_funding = AdminWalletCommitFunding {
        wallet_service: std::sync::Arc::clone(&wallet_service),
        preview: input
            .preview
            .ok_or("Review the transaction fees before sending")?,
        device: env.hw_device,
    };
    let reveal_change_address = wallet_service
        .reveal_change_address()
        .await
        .map_err(|e| e.to_string())?;
    let reveal_change_spk = reveal_change_address.script_pubkey();

    let fee_rate = FeeRate::new(input.fee_rate_sat_per_kvb, FALLBACK_MIN_RELAY_SAT_PER_KVB)
        .map_err(|e| e.to_string())?;

    let signatures: Vec<Signature> = input
        .signatures
        .into_iter()
        .map(|s| Signature {
            signer_pubkey: s.signer_pubkey,
            signature_hex: s.signature_hex,
        })
        .collect();

    let (commit_txid, reveal_txid) = proposals::broadcast_manual(
        &broadcasters,
        &env.asm_rpc_url,
        env.magic_bytes,
        env.network,
        &input.action_hex,
        input.seq_no,
        &input.authority,
        &signatures,
        fee_rate,
        &commit_funding,
        reveal_change_spk,
        &envelope_cache,
    )
    .await
    .map_err(map_broadcast_error)?;

    Ok(BroadcastResultDto {
        action_id: format!(
            "manual-{}",
            &input.action_hex[..input.action_hex.len().min(16)]
        ),
        proposal_status: "approved".to_string(),
        broadcast_status: "reveal_broadcasted".to_string(),
        commit_txid,
        reveal_txid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use desktop_app::domain::action::{Action, MultisigUpdate, SafeHarborDescriptor};
    use desktop_app::domain::authority::Authority;
    use desktop_app::domain::signer_id::SignerId;
    use desktop_app::infrastructure::action_codec::encode_hex;

    fn signer_update(role: Authority) -> Action {
        Action::MultisigUpdate(MultisigUpdate {
            role,
            add_signers: vec![SignerId::from_pubkey_hex(
                "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
            )
            .unwrap()],
            remove_signers: vec![],
            new_threshold: std::num::NonZeroU8::new(2).unwrap(),
        })
    }

    /// `actionType` is a closed zod enum on the other side of this boundary, and a value it does
    /// not know fails the parse of every proposal in the same list — so what this function emits
    /// has to stay in step with `decodedActionSchema`'s sibling enum in `ipc-schemas.ts`. Every
    /// read surface derives its label from this string, and `"unknown"` would list a proposal as
    /// *Unknown* with its raw payload.
    ///
    /// The administrator row is not redundant with the council one: the function binds
    /// `update.role`, so the regression it guards — every multisig update suddenly answering the
    /// council's name — is real.
    #[test]
    fn action_type_from_hex_names_every_security_council_action() {
        let destination = SafeHarborDescriptor::from_hex(
            "0479be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .expect("valid P2TR descriptor");
        let cases = [
            (Action::Defcon1, "defcon_1"),
            (Action::Defcon3, "defcon_3"),
            (
                Action::SafeHarborAddressUpdate(destination),
                "safe_harbor_address_update",
            ),
            (
                signer_update(Authority::SecurityCouncil),
                "council_signer_update",
            ),
            (signer_update(Authority::StrataAdmin), "multisig_update"),
        ];
        for (action, expected) in cases {
            let hex = encode_hex(&action).expect("encode should succeed");
            assert_eq!(action_type_from_hex(&None, &hex), expected, "{action:?}");
        }
    }

    #[test]
    fn action_type_from_hex_requires_cancel_bytes_for_a_cancel_record() {
        let target = Some("target".to_string());
        let update_hex = encode_hex(&Action::Defcon3).unwrap();
        assert_eq!(action_type_from_hex(&target, "not-valid-hex"), "unknown");
        assert_eq!(action_type_from_hex(&target, &update_hex), "unknown");
    }

    #[test]
    fn action_type_from_hex_recognizes_cancel_bytes_with_or_without_metadata() {
        use desktop_app::infrastructure::action_codec::encode_cancel_hex_for_target;

        let update_hex = encode_hex(&Action::Defcon3).unwrap();
        let cancel_hex = encode_cancel_hex_for_target(&update_hex, 7).unwrap();

        for target in [None, Some("target".to_string())] {
            assert_eq!(action_type_from_hex(&target, &cancel_hex), "cancel");
        }
    }
}

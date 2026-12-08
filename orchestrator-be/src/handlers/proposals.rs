use crate::{
    application::proposals,
    domain::proposal::{ActionId, Proposal, ProposalSignature, ProposalStatus},
    error::{AppError, Result},
    handlers::auth_session::AuthenticatedSession,
    infrastructure::{action_codec, asm_role_membership},
    state::AppState,
};

// ─── Extended response types ─────────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct ProposalResponse {
    #[serde(flatten)]
    pub proposal: Proposal,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provisional_status: Option<ProposalStatus>,
    pub is_cancelable: bool,
    /// `commit_broadcasted` with no txid and a claim past the reclaim window: nothing was
    /// published and Send is open again. `false` while the claimer may still be at the device.
    pub broadcast_claim_stale: bool,
    /// When the proposal stops being signable, from the window this backend enforces (#551).
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct CancelProposalSummary {
    pub action_id: ActionId,
    pub status: ProposalStatus,
    pub signatures: Vec<ProposalSignature>,
    pub required_signatures: u16,
}

#[derive(Debug, Serialize)]
pub struct ProposalDetailResponse {
    #[serde(flatten)]
    pub proposal: ProposalResponse,
    pub cancel_proposal: Option<CancelProposalSummary>,
}

#[derive(Debug, Serialize)]
pub struct NextSeqNoResponse {
    pub next_seq_no: u64,
}

#[derive(Debug, Serialize)]
pub struct CancelTargetStatusResponse {
    pub target_queued: bool,
}
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};

// ─── Request types ──────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CreateProposalRequest {
    pub seq_no: u64,
    pub action_hex: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
    /// Optional human-written label. Absent on clients that predate the field.
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ApproveActionRequest {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

#[derive(Debug, Deserialize)]
pub struct ListProposalsQuery {
    pub status: Option<ProposalStatus>,
}

#[derive(Debug, Serialize)]
pub struct ProposalListResponse {
    pub proposals: Vec<ProposalResponse>,
}

/// Enrich a proposal with the cancelability the desktop reads instead of guessing by authority.
///
/// One `strata_asm_getStatus` per response. Every handler that returns a proposal goes through
/// here, so a value written by one endpoint and read from another cannot disagree.
async fn proposal_response(state: &AppState, proposal: Proposal) -> ProposalResponse {
    let resolver = asm_role_membership::ConfirmationDepthResolver::fetch(&state.asm_rpc_url).await;
    ProposalResponse {
        provisional_status: None,
        is_cancelable: resolver.is_cancelable_for_hex(&proposal.action_hex),
        broadcast_claim_stale: proposals::empty_claim_is_stale(&proposal, chrono::Utc::now()),
        expires_at: proposals::expires_at(&proposal, state.proposal_expiry_days),
        proposal,
    }
}

// ─── Handlers ───────────────────────────────────────────────────────────────

pub async fn create_proposal(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Json(body): Json<CreateProposalRequest>,
) -> Result<(StatusCode, Json<ProposalResponse>)> {
    let sig = ProposalSignature {
        signer_pubkey: body.signer_pubkey,
        signature_hex: body.signature_hex,
    };

    let action =
        action_codec::decode_multisig_action_hex(&body.action_hex).map_err(AppError::BadRequest)?;

    if matches!(
        action,
        strata_asm_txs_admin::actions::MultisigAction::Cancel(_)
    ) {
        return Err(AppError::BadRequest(
            "create cancels with POST /proposals/:action_id/cancel".into(),
        ));
    }

    asm_role_membership::require_authorized_for_action(auth.authority, &action)?;

    let required_signatures =
        asm_role_membership::threshold_for_authority(&state.asm_rpc_url, auth.authority).await?;

    let proposal = proposals::create_update_action(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.network,
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        body.seq_no,
        &body.action_hex,
        &sig,
        required_signatures,
        body.title,
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(proposal_response(&state, proposal).await),
    ))
}

pub async fn get_next_seq_no(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
) -> Result<Json<NextSeqNoResponse>> {
    let next_seq_no = proposals::next_seq_no_for_authority(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        auth.authority,
    )
    .await?;
    Ok(Json(NextSeqNoResponse { next_seq_no }))
}

#[tracing::instrument(skip(state, auth), fields(authority = ?auth.authority))]
pub async fn list_proposals(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Query(query): Query<ListProposalsQuery>,
) -> Result<Json<ProposalListResponse>> {
    let provisional = proposals::reconcile_enacted_for_authority(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.btc_client.as_ref(),
        state.network,
        auth.authority,
    )
    .await?;

    let raw = proposals::list_proposals(state.repo.as_ref(), auth.authority, query.status).await?;

    let mut checked = Vec::with_capacity(raw.len());
    for p in raw {
        checked.push(if provisional.contains_key(&p.action_id) {
            p
        } else {
            proposals::expire_if_overdue(state.repo.as_ref(), p, state.proposal_expiry_days).await?
        });
    }

    if checked.is_empty() {
        return Ok(Json(ProposalListResponse { proposals: vec![] }));
    }

    // One depth read for the whole page: `is_cancelable_for_hex` answers from the table, so a
    // listing of N proposals is one round trip and not N.
    let resolver = asm_role_membership::ConfirmationDepthResolver::fetch(&state.asm_rpc_url).await;
    let proposals = checked
        .into_iter()
        .map(|proposal| ProposalResponse {
            provisional_status: provisional.get(&proposal.action_id).copied().filter(|_| {
                matches!(
                    proposal.status,
                    ProposalStatus::Pending | ProposalStatus::Approved
                )
            }),
            is_cancelable: resolver.is_cancelable_for_hex(&proposal.action_hex),
            broadcast_claim_stale: proposals::empty_claim_is_stale(&proposal, chrono::Utc::now()),
            expires_at: proposals::expires_at(&proposal, state.proposal_expiry_days),
            proposal,
        })
        .collect();

    Ok(Json(ProposalListResponse { proposals }))
}

#[tracing::instrument(skip(state, auth), fields(action_id, authority = ?auth.authority))]
pub async fn get_proposal(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
) -> Result<Json<ProposalDetailResponse>> {
    let action_id = ActionId(action_id);
    let provisional = proposals::reconcile_enacted_for_action(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.btc_client.as_ref(),
        state.network,
        auth.authority,
        &action_id,
    )
    .await?;
    proposals::reconcile_reveal_confirmed_facts(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.btc_client.as_ref(),
        &action_id,
    )
    .await?;

    let proposal =
        proposals::get_update_action(state.repo.as_ref(), auth.authority, &action_id).await?;
    let word = provisional.get(&action_id).copied().filter(|_| {
        matches!(
            proposal.status,
            ProposalStatus::Pending | ProposalStatus::Approved
        )
    });
    let proposal = if word.is_some() {
        proposal
    } else {
        proposals::expire_if_overdue(state.repo.as_ref(), proposal, state.proposal_expiry_days)
            .await?
    };

    let cancel_proposal = state
        .repo
        .find_cancel_for_target(&action_id)
        .await?
        .map(|c| CancelProposalSummary {
            action_id: c.action_id,
            status: c.status,
            signatures: c.signatures,
            required_signatures: c.required_signatures,
        });

    let mut response = proposal_response(&state, proposal).await;
    response.provisional_status = word;

    Ok(Json(ProposalDetailResponse {
        proposal: response,
        cancel_proposal,
    }))
}

/// Pre-broadcast guard for Cancel proposals: reports whether the target proposal is still
/// `Approved` in our records. If it is not (e.g. already `Enacted` via the normal flow), the
/// ASM would reject the Cancel tx and the UI should not allow broadcasting it.
#[tracing::instrument(skip(state, auth), fields(action_id, authority = ?auth.authority))]
pub async fn get_cancel_target_status(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
) -> Result<Json<CancelTargetStatusResponse>> {
    let action_id = ActionId(action_id);
    let target_queued =
        proposals::get_cancel_target_status(state.repo.as_ref(), auth.authority, &action_id)
            .await?;

    Ok(Json(CancelTargetStatusResponse { target_queued }))
}

#[derive(Debug, Deserialize)]
pub struct CreateCancelProposalRequest {
    pub seq_no: u64,
    pub action_hex: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
}

pub async fn create_cancel_proposal(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
    Json(body): Json<CreateCancelProposalRequest>,
) -> Result<Json<ProposalResponse>> {
    if !body.signer_pubkey.eq_ignore_ascii_case(&auth.signer_pubkey) {
        return Err(AppError::Unauthorized);
    }

    let proposal = proposals::create_cancel_proposal(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.network,
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        ActionId(action_id),
        body.seq_no,
        &body.action_hex,
        &body.signature_hex,
    )
    .await?;

    Ok(Json(proposal_response(&state, proposal).await))
}

#[tracing::instrument(skip(state, auth, body), fields(action_id, authority = ?auth.authority))]
pub async fn approve_action(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
    Json(body): Json<ApproveActionRequest>,
) -> Result<Json<ProposalResponse>> {
    let sig = ProposalSignature {
        signer_pubkey: body.signer_pubkey,
        signature_hex: body.signature_hex,
    };

    let proposal = proposals::approve_action(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        state.network,
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        &ActionId(action_id),
        &sig,
    )
    .await?;

    Ok(Json(proposal_response(&state, proposal).await))
}

#[derive(Debug, Deserialize)]
pub struct PatchProposalBody {
    pub proposal_status: String,
}

/// Explicit pending → approved transition (P-012 / ADR-006).
#[tracing::instrument(skip(state, auth, body), fields(action_id, authority = ?auth.authority))]
pub async fn patch_proposal(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
    Json(body): Json<PatchProposalBody>,
) -> Result<Json<ProposalResponse>> {
    if body.proposal_status != "approved" {
        return Err(AppError::BadRequest(format!(
            "unsupported proposal_status: {}",
            body.proposal_status
        )));
    }

    let proposal = proposals::transition_to_approved(
        state.repo.as_ref(),
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        &state.asm_rpc_url,
        &ActionId(action_id),
    )
    .await?;

    Ok(Json(proposal_response(&state, proposal).await))
}

/// Coordination-only: desktop claims broadcast before local commit/reveal (P-066).
#[tracing::instrument(skip(state, auth), fields(action_id, authority = ?auth.authority))]
pub async fn claim_broadcast(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
) -> Result<Json<ProposalResponse>> {
    let action_id = ActionId(action_id);
    proposals::release_abandoned_broadcasts_for_authority(
        state.repo.as_ref(),
        auth.authority,
        state.btc_client.as_ref(),
        state.network,
    )
    .await;

    let proposal = proposals::claim_broadcast_coordination(
        state.repo.as_ref(),
        auth.authority,
        &state.asm_rpc_url,
        &action_id,
    )
    .await?;
    Ok(Json(proposal_response(&state, proposal).await))
}

#[derive(Debug, Deserialize)]
pub struct RegisterBroadcastAttemptBody {
    pub commit_txid: String,
    pub reveal_txid: String,
}

/// Coordination-only: a signer registers their own commit + reveal pair beside the one in
/// flight, before broadcasting it (#605).
#[tracing::instrument(skip(state, auth, body), fields(action_id, authority = ?auth.authority))]
pub async fn register_broadcast_attempt(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
    Json(body): Json<RegisterBroadcastAttemptBody>,
) -> Result<Json<ProposalResponse>> {
    let action_id = ActionId(action_id);
    let proposal = proposals::register_additional_pair(
        state.repo.as_ref(),
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        &state.asm_rpc_url,
        state.btc_client.as_ref(),
        &action_id,
        &body.commit_txid,
        &body.reveal_txid,
    )
    .await?;
    Ok(Json(proposal_response(&state, proposal).await))
}

/// Coordination-only: whether this signer may send their own pair now, asked before the device
/// signs anything (#605). `409` with the same text the registration would answer.
#[tracing::instrument(skip(state, auth), fields(action_id, authority = ?auth.authority))]
pub async fn check_broadcast_attempt(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
) -> Result<Json<ProposalResponse>> {
    let action_id = ActionId(action_id);
    let proposal = proposals::check_additional_pair(
        state.repo.as_ref(),
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        &state.asm_rpc_url,
        state.btc_client.as_ref(),
        &action_id,
    )
    .await?;
    Ok(Json(proposal_response(&state, proposal).await))
}

#[derive(Debug, Deserialize)]
pub struct ReportBroadcastProgressBody {
    pub broadcast_status: String,
    pub proposal_status: Option<String>,
    pub commit_txid: Option<String>,
    pub reveal_txid: Option<String>,
    pub broadcast_error: Option<String>,
}

/// Coordination-only: desktop reports txids / sub-status after local Bitcoin steps (P-066).
#[tracing::instrument(skip(state, auth, body), fields(action_id, authority = ?auth.authority))]
pub async fn report_broadcast_progress(
    State(state): State<AppState>,
    auth: AuthenticatedSession,
    Path(action_id): Path<String>,
    Json(body): Json<ReportBroadcastProgressBody>,
) -> Result<Json<ProposalResponse>> {
    let action_id = ActionId(action_id);
    let proposal = proposals::report_broadcast_progress(
        state.repo.as_ref(),
        &state.asm_rpc_url,
        proposals::SessionContext {
            authority: auth.authority,
            signer_pubkey: &auth.signer_pubkey,
        },
        &action_id,
        state.btc_client.as_ref(),
        state.network,
        proposals::ReportBroadcastProgressRequest {
            broadcast_status: body.broadcast_status,
            proposal_status: body.proposal_status,
            commit_txid: body.commit_txid,
            reveal_txid: body.reveal_txid,
            broadcast_error: body.broadcast_error,
        },
    )
    .await?;
    Ok(Json(proposal_response(&state, proposal).await))
}

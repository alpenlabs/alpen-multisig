//! Proposal management — application layer entry point for the desktop app.
//!
//! Public API mirrors the PRD's `MultisigBackend` trait semantics:
//! - `create_update_action(action_hex, seq_no, signature)` — propose + first signature
//! - `approve_action(action_id, signature)` — add approval signature
//! - `create_cancel_action(target_action_id, action_hex, seq_no, signature)` — propose a cancel
//! - `get_update_action(action_id)` — fetch proposal detail
//!
//! Authority is implicit — bound to the authenticated session, not passed per call.
//! Signing and action encoding happen before reaching this layer.

use bitcoin::{Network, ScriptBuf};
use strata_l1_txfmt::MagicBytes;

use crate::application::commit_funding::CommitFunding;
use crate::application::orchestrator_client::{
    ApproveActionRequest, CreateCancelProposalRequest, CreateProposalRequest, OrchestratorClient,
    OrchestratorError, RegisterBroadcastAttemptRequest, ReportBroadcastProgressRequest,
    TransitionProposalRequest,
};
use crate::application::tx_broadcaster::{broadcast_pair_with_fallback, TxBroadcaster, TxOutcome};
use crate::domain::proposal::{Proposal, Signature};
use crate::infrastructure::asm_role_membership;
use crate::infrastructure::broadcast_tx;

/// Errors that can occur during proposal operations.
#[derive(Debug, thiserror::Error)]
pub enum ProposalError {
    #[error("Orchestrator error: {0}")]
    Orchestrator(#[from] OrchestratorError),
}

/// Signed bytes for manual submission. Never include these in coordinator reports.
#[derive(Debug, Clone)]
pub struct SignedTransactions {
    pub commit_tx_hex: String,
    pub reveal_tx_hex: String,
}

impl SignedTransactions {
    fn new(commit: &bitcoin::Transaction, reveal: &bitcoin::Transaction) -> Self {
        Self {
            commit_tx_hex: broadcast_tx::tx_to_hex(commit),
            reveal_tx_hex: broadcast_tx::tx_to_hex(reveal),
        }
    }
}

/// Errors that can occur during direct broadcast from Tauri.
#[derive(Debug, thiserror::Error)]
pub enum BroadcastError {
    /// Any orchestrator call in the broadcast flow: fetching the proposal, claiming the
    /// coordination, or reporting progress afterwards. Named for the boundary rather than for one
    /// of its callers — it used to read "failed to fetch proposal", which sent a reader of the
    /// logs looking at the read path for a failure that happened while reporting.
    #[error("orchestrator request failed: {0}")]
    Orchestrator(#[from] OrchestratorError),
    #[error("broadcast setup error: {0}")]
    Setup(String),
    /// The pre-registration was answered, but the row tracks a different reveal (#605). Nothing
    /// was broadcast, and `failed` must not be reported: that row belongs to the other pair.
    #[error(
        "the orchestrator is tracking a different commit and reveal, so this one was not registered"
    )]
    PairNotRegistered,
    /// Both transactions were signed before registration failed.
    #[error("{source}")]
    RegistrationFailed {
        source: Box<BroadcastError>,
        transactions: SignedTransactions,
    },
    /// No broadcaster could be reached. The wallet checks for a manual broadcast.
    #[error("all broadcasters failed: {errors:?}")]
    AllBroadcastersFailed {
        transactions: SignedTransactions,
        errors: Vec<(String, String)>,
    },
    /// Every source that answered refused the commit and none may hold it (#516): its coins
    /// are free again and `failed` is reported, so the send can be retried from scratch.
    #[error("the commit was rejected: {errors:?}")]
    BroadcastRejected {
        transactions: SignedTransactions,
        errors: Vec<(String, String)>,
    },
    /// No broadcaster confirmed or refused the commit, and one may hold it (#516). Its coins
    /// stay reserved and `failed` is not reported: the bundle may be
    /// live, so a fresh send could fund a second commit.
    #[error("the commit {commit_txid} may have been broadcast: {errors:?}")]
    BroadcastUncertain {
        transactions: SignedTransactions,
        commit_txid: String,
        errors: Vec<(String, String)>,
    },
    /// The commit is on the network but its reveal was not accepted (#516). The commit is
    /// recorded in the wallet, and `failed` is not
    /// reported (the commit is live).
    #[error(
        "the commit {commit_txid} is on the network but its reveal {reveal_txid} was not accepted: {errors:?}"
    )]
    RevealNotBroadcast {
        transactions: SignedTransactions,
        commit_txid: String,
        reveal_txid: String,
        errors: Vec<(String, String)>,
    },
}

impl BroadcastError {
    pub fn signed_transactions(&self) -> Option<&SignedTransactions> {
        match self {
            Self::RegistrationFailed { transactions, .. }
            | Self::AllBroadcastersFailed { transactions, .. }
            | Self::BroadcastRejected { transactions, .. }
            | Self::BroadcastUncertain { transactions, .. }
            | Self::RevealNotBroadcast { transactions, .. } => Some(transactions),
            Self::Orchestrator(_) | Self::Setup(_) | Self::PairNotRegistered => None,
        }
    }
}

use crate::application::commit_funding::build_pair;
use crate::domain::fee_rate::FeeRate;
use crate::infrastructure::admin_wallet::EnvelopeKeyCache;

/// Assemble commit/reveal artifacts for an approved proposal without submitting to the network.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_broadcast_bundle(
    client: &dyn OrchestratorClient,
    asm_rpc_url: &str,
    network: Network,
    action_id: &str,
    fee_rate: FeeRate,
    envelope_cache: &EnvelopeKeyCache,
    magic_bytes: MagicBytes,
    change_script: ScriptBuf,
) -> Result<(bitcoin::Address, u64), BroadcastError> {
    let proposal = client.get_proposal(action_id).await?;

    if proposal.status != "approved" {
        return Err(BroadcastError::Setup(format!(
            "proposal must be in 'approved' state to broadcast (current: {})",
            proposal.status
        )));
    }

    let canonical_keys =
        asm_role_membership::ordered_keys_for_authority(asm_rpc_url, proposal.authority)
            .await
            .map_err(BroadcastError::Setup)?;

    let sighash = broadcast_tx::compute_sighash(proposal.seq_no, &proposal.action_hex, network)
        .map_err(BroadcastError::Setup)?;

    let payload = broadcast_tx::build_signed_payload_bytes(
        proposal.seq_no,
        &proposal.action_hex,
        &proposal.signatures,
        &canonical_keys,
        &sighash,
    )
    .map_err(BroadcastError::Setup)?;

    let envelope_keypair = envelope_cache.get_or_generate(&payload);
    let reveal = broadcast_tx::Reveal::new(
        &envelope_keypair,
        &payload,
        network,
        &proposal.action_hex,
        magic_bytes,
        change_script,
    )
    .map_err(BroadcastError::Setup)?;
    let amount = reveal
        .commit_amount(fee_rate)
        .map_err(BroadcastError::Setup)?;

    Ok((reveal.commit_address, amount))
}

/// Attempts per progress report around the broadcast (#516). Small and bounded: the report is
/// idempotent. Giving up on the pre-registration aborts the send before anything is broadcast;
/// giving up after the broadcast leaves the row at `commit_broadcasted`, which already holds
/// both txids — never `failed`.
const REPORT_ATTEMPTS: u32 = 3;
const REPORT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

async fn report_broadcast(
    client: &dyn OrchestratorClient,
    action_id: &str,
    broadcast_status: &str,
    proposal_status: Option<&str>,
    commit_txid: Option<&str>,
    reveal_txid: Option<&str>,
    broadcast_error: Option<&str>,
) -> Result<(), BroadcastError> {
    client
        .report_broadcast_progress(
            action_id,
            ReportBroadcastProgressRequest {
                broadcast_status: broadcast_status.to_string(),
                proposal_status: proposal_status.map(str::to_string),
                commit_txid: commit_txid.map(str::to_string),
                reveal_txid: reveal_txid.map(str::to_string),
                broadcast_error: broadcast_error.map(str::to_string),
            },
        )
        .await?;
    Ok(())
}

/// Reports broadcast progress, retrying up to [`REPORT_ATTEMPTS`] times (#516).
///
/// A response that tracks a different reveal is a decided refusal (#605): the orchestrator
/// ignored the report, so retrying would not register this pair. The caller must not broadcast it.
async fn report_with_retry(
    client: &dyn OrchestratorClient,
    action_id: &str,
    broadcast_status: &str,
    commit_txid: &str,
    reveal_txid: Option<&str>,
) -> Result<(), BroadcastError> {
    let mut attempt = 1;
    loop {
        let reported = client
            .report_broadcast_progress(
                action_id,
                ReportBroadcastProgressRequest {
                    broadcast_status: broadcast_status.to_string(),
                    proposal_status: None,
                    commit_txid: Some(commit_txid.to_string()),
                    reveal_txid: reveal_txid.map(str::to_string),
                    broadcast_error: None,
                },
            )
            .await;
        match reported {
            Ok(proposal) => {
                let kept = reveal_txid.is_none_or(|reveal| {
                    proposal
                        .reveal_txid
                        .as_deref()
                        .is_some_and(|tracked| tracked.eq_ignore_ascii_case(reveal))
                });
                if !kept {
                    return Err(BroadcastError::PairNotRegistered);
                }
                return Ok(());
            }
            // A decided refusal, such as the per-signer pair limit (#605): retrying changes nothing.
            Err(OrchestratorError::Backend {
                status: 409,
                message,
            }) => return Err(BroadcastError::Setup(claim_conflict_message(&message))),
            Err(e) if attempt < REPORT_ATTEMPTS => {
                tracing::warn!(action_id, broadcast_status, attempt, error = %e, "progress report failed; retrying");
                tokio::time::sleep(REPORT_RETRY_DELAY).await;
                attempt += 1;
            }
            Err(e) => return Err(BroadcastError::Orchestrator(e)),
        }
    }
}

/// Registers this signer's own pair beside the one in flight (#605), retrying up to
/// [`REPORT_ATTEMPTS`] times like the pre-registration it stands in for. The orchestrator accepts
/// the same pair from the same signer again, so a registration whose response was lost succeeds on
/// the retry. A `409` is a decided refusal and is not retried.
async fn register_with_retry(
    client: &dyn OrchestratorClient,
    action_id: &str,
    commit_txid: &str,
    reveal_txid: &str,
) -> Result<(), BroadcastError> {
    let mut attempt = 1;
    loop {
        let registered = client
            .register_broadcast_attempt(
                action_id,
                RegisterBroadcastAttemptRequest {
                    commit_txid: commit_txid.to_string(),
                    reveal_txid: reveal_txid.to_string(),
                },
            )
            .await;
        match registered {
            Ok(_) => return Ok(()),
            Err(OrchestratorError::Backend {
                status: 409,
                message,
            }) => return Err(BroadcastError::Setup(claim_conflict_message(&message))),
            Err(e) if attempt < REPORT_ATTEMPTS => {
                tracing::warn!(action_id, attempt, error = %e, "pair registration failed; retrying");
                tokio::time::sleep(REPORT_RETRY_DELAY).await;
                attempt += 1;
            }
            Err(e) => return Err(BroadcastError::Orchestrator(e)),
        }
    }
}

/// Broadcasts the bundle (spec §8: Electrum first, node fallback; the first source that lands
/// both wins) and settles the commit from the broadcasters' own answer (#516).
async fn broadcast_bundle(
    broadcasters: &[std::sync::Arc<dyn TxBroadcaster>],
    commit_funding: &dyn CommitFunding,
    commit_tx: &bitcoin::Transaction,
    reveal_tx: &bitcoin::Transaction,
) -> Result<(), BroadcastError> {
    let transactions = SignedTransactions::new(commit_tx, reveal_tx);
    let Err(failure) = broadcast_pair_with_fallback(
        broadcasters,
        &transactions.commit_tx_hex,
        &transactions.reveal_tx_hex,
    )
    .await
    else {
        commit_funding.record_broadcast(commit_tx).await;
        commit_funding.record_broadcast(reveal_tx).await;
        return Ok(());
    };

    let commit_txid = commit_tx.compute_txid();
    let errors = failure.by_source();
    let error = match failure.outcome {
        TxOutcome::Accepted => {
            commit_funding.record_broadcast(commit_tx).await;

            BroadcastError::RevealNotBroadcast {
                transactions,
                commit_txid: commit_txid.to_string(),
                reveal_txid: reveal_tx.compute_txid().to_string(),
                errors,
            }
        }
        TxOutcome::Rejected => {
            commit_funding.release(commit_txid);

            BroadcastError::BroadcastRejected {
                transactions,
                errors,
            }
        }
        TxOutcome::NotDelivered => {
            commit_funding.track_unsettled(commit_tx);

            BroadcastError::AllBroadcastersFailed {
                transactions,
                errors,
            }
        }
        TxOutcome::Ambiguous => {
            commit_funding.track_unsettled(commit_tx);

            BroadcastError::BroadcastUncertain {
                transactions,
                commit_txid: commit_txid.to_string(),
                errors,
            }
        }
    };

    Err(error)
}

/// How a send takes its place on the proposal (#605).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendMode {
    /// Take the claim: the first send, or a retry after `failed`.
    Claim,
    /// Send this signer's own pair beside the one another signer has in flight. No claim: the
    /// pair is registered with the orchestrator instead of pre-registered on a claimed row, and
    /// until it is, the row is not this desktop's to report on.
    AdditionalPair,
}

/// Pre-sign and broadcast the pair, then return both transaction IDs.
#[allow(clippy::too_many_arguments)]
pub async fn submit_commit_then_reveal(
    client: &dyn OrchestratorClient,
    broadcasters: &[std::sync::Arc<dyn TxBroadcaster>],
    asm_rpc_url: &str,
    magic_bytes: MagicBytes,
    network: Network,
    action_id: &str,
    fee_rate: FeeRate,
    commit_funding: &dyn CommitFunding,
    reveal_change_spk: ScriptBuf,
    envelope_cache: &EnvelopeKeyCache,
    mode: SendMode,
) -> Result<(String, String), BroadcastError> {
    // Beside another signer's pair, ask before the device signs anything (#605): a refusal then
    // costs no signature. The screen chose the mode from an older row; if nothing is in flight any
    // more, this send is an ordinary claim.
    let mut mode = mode;
    let taken = match mode {
        SendMode::Claim => client.claim_broadcast(action_id).await,
        SendMode::AdditionalPair => match client.check_broadcast_attempt(action_id).await {
            Err(OrchestratorError::Backend {
                status: 409,
                message,
            }) if message.contains(NO_PAIR_IN_FLIGHT) => {
                tracing::info!(
                    action_id,
                    "no pair in flight any more; claiming instead of sending another pair"
                );
                mode = SendMode::Claim;
                client.claim_broadcast(action_id).await
            }
            checked => checked,
        },
    };
    let proposal = taken.map_err(|e| {
        if let OrchestratorError::Backend {
            status: 409,
            message,
        } = &e
        {
            BroadcastError::Setup(claim_conflict_message(message))
        } else {
            BroadcastError::Orchestrator(e)
        }
    })?;

    if proposal.status != "approved" {
        return Err(BroadcastError::Setup(format!(
            "proposal must be in 'approved' state to broadcast (current: {})",
            proposal.status
        )));
    }

    let canonical_keys =
        asm_role_membership::ordered_keys_for_authority(asm_rpc_url, proposal.authority)
            .await
            .map_err(BroadcastError::Setup)?;

    let sighash = broadcast_tx::compute_sighash(proposal.seq_no, &proposal.action_hex, network)
        .map_err(BroadcastError::Setup)?;

    let payload = broadcast_tx::build_signed_payload_bytes(
        proposal.seq_no,
        &proposal.action_hex,
        &proposal.signatures,
        &canonical_keys,
        &sighash,
    )
    .map_err(BroadcastError::Setup)?;

    // What the error path must undo (#516): a signed commit that never reached the broadcast
    // gives its reserved inputs back; a commit that may be live is never reported `failed`.
    let mut unbroadcast_commit: Option<bitcoin::Txid> = None;
    // A claimed row is this desktop's from the claim on. Beside another signer's pair it becomes
    // ours only once our pair is registered: a failure before that must not touch the row.
    let mut report_failed = mode == SendMode::Claim;
    // The pair once built, named on a `failed` report (#605). The orchestrator applies that report
    // only while the row tracks this very pair — or is still our empty claim — so it also undoes a
    // registration that landed although its response was lost, and touches nothing otherwise.
    let mut built_pair: Option<(String, String)> = None;

    let broadcast_result: Result<(String, String), BroadcastError> = async {
        let envelope_keypair = envelope_cache.get_or_generate(&payload);
        let reveal = broadcast_tx::Reveal::new(&envelope_keypair, &payload, network, &proposal.action_hex, magic_bytes, reveal_change_spk)
            .map_err(BroadcastError::Setup)?;
        let (commit_tx, reveal_tx) = build_pair(commit_funding, reveal, &envelope_keypair, fee_rate)
            .await.map_err(BroadcastError::Setup)?;
        envelope_cache.evict(&payload);
        unbroadcast_commit = Some(commit_tx.compute_txid());

        let commit_txid = commit_tx.compute_txid().to_string();
        let reveal_txid = reveal_tx.compute_txid().to_string();
        built_pair = Some((commit_txid.clone(), reveal_txid.clone()));

        // Step 5b: Pre-register both txids with the orchestrator BEFORE any broadcast (#516).
        // Same status the claim set; the backend keeps the txids (COALESCE). A bundle the
        // orchestrator cannot track would be unrecoverable if the later reports never land, so
        // if this fails nothing is broadcast: the coins are released and `failed` reported by
        // the error path below.
        let registered = match mode {
            SendMode::Claim => {
                report_with_retry(
                    client,
                    action_id,
                    "commit_broadcasted",
                    &commit_txid,
                    Some(&reveal_txid),
                )
                .await
            }
            SendMode::AdditionalPair => {
                register_with_retry(client, action_id, &commit_txid, &reveal_txid).await
            }
        };
        if let Err(e) = registered {
            // A row that tracks another pair is left to it. A claimed row is ours otherwise, and
            // `failed` reopens the claim. Beside another signer's pair, a refused registration
            // touches nothing; only one whose answer never came back may have landed, and is
            // undone by `failed` naming this pair (#605).
            report_failed = match mode {
                SendMode::Claim => !matches!(e, BroadcastError::PairNotRegistered),
                SendMode::AdditionalPair => matches!(e, BroadcastError::Orchestrator(_)),
            };
            return Err(BroadcastError::RegistrationFailed {
                source: Box::new(e),
                transactions: SignedTransactions::new(&commit_tx, &reveal_tx),
            });
        }

        // Step 6: Broadcast — Electrum first, node fallback. From here the broadcasters' answer
        // settles the commit's reservation and whether `failed` may be reported (#516).
        unbroadcast_commit = None;
        if let Err(failure) = broadcast_bundle(
            broadcasters,
            commit_funding,
            &commit_tx,
            &reveal_tx,
        )
        .await
        {
            report_failed = matches!(failure, BroadcastError::BroadcastRejected { .. });
            return Err(failure);
        }

        if let Err(e) = report_with_retry(
            client,
            action_id,
            "reveal_broadcasted",
            &commit_txid,
            Some(&reveal_txid),
        )
        .await
        {
            tracing::error!(action_id, error = %e, "bundle is on the network but its reveal_broadcasted report failed; the txids are already registered");
        }

        Ok((commit_txid, reveal_txid))
    }
    .await;

    if let Err(ref e) = broadcast_result {
        if let Some(txid) = unbroadcast_commit {
            commit_funding.release(txid);
        }
        // Beside another signer's pair, the row is ours only while it tracks this pair (#605). The
        // orchestrator also applies a report to a row with no pair — but that empty claim is
        // another signer's, so ask first.
        if report_failed && mode == SendMode::AdditionalPair {
            let own_reveal = built_pair.as_ref().map(|(_, reveal)| reveal.as_str());
            report_failed = match (own_reveal, client.get_proposal(action_id).await) {
                (Some(own), Ok(row)) => row
                    .reveal_txid
                    .as_deref()
                    .is_some_and(|tracked| tracked.eq_ignore_ascii_case(own)),
                _ => false,
            };
        }
        if report_failed {
            let (commit_txid, reveal_txid) = match &built_pair {
                Some((commit, reveal)) => (Some(commit.as_str()), Some(reveal.as_str())),
                None => (None, None),
            };
            let _ = report_broadcast(
                client,
                action_id,
                "failed",
                None,
                commit_txid,
                reveal_txid,
                Some(&e.to_string()),
            )
            .await;
        } else {
            tracing::error!(action_id, error = %e, "broadcast failed but the commit may be live; not reporting failed");
        }
    }

    broadcast_result
}

/// Prepare the commit amount for a manual proposal (no orchestrator fetch).
///
/// `authority` is the wire-format string (e.g. `"strata_admin"`).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_broadcast_manual(
    asm_rpc_url: &str,
    network: Network,
    action_hex: &str,
    seq_no: u64,
    authority: &str,
    signatures: &[Signature],
    fee_rate: FeeRate,
    envelope_cache: &EnvelopeKeyCache,
    magic_bytes: MagicBytes,
    change_script: ScriptBuf,
) -> Result<(bitcoin::Address, u64), BroadcastError> {
    let auth = crate::domain::authority::Authority::from_wire(authority)
        .map_err(|e| BroadcastError::Setup(e.to_string()))?;
    let canonical_keys = asm_role_membership::ordered_keys_for_authority(asm_rpc_url, auth)
        .await
        .map_err(BroadcastError::Setup)?;

    let proxy_sigs: Vec<crate::domain::proposal::ProposalSignature> = signatures
        .iter()
        .map(|s| crate::domain::proposal::ProposalSignature {
            signer_pubkey: s.signer_pubkey.clone(),
            signature_hex: s.signature_hex.clone(),
        })
        .collect();

    let sighash = broadcast_tx::compute_sighash(seq_no, action_hex, network)
        .map_err(BroadcastError::Setup)?;

    let payload = broadcast_tx::build_signed_payload_bytes(
        seq_no,
        action_hex,
        &proxy_sigs,
        &canonical_keys,
        &sighash,
    )
    .map_err(BroadcastError::Setup)?;

    let envelope_keypair = envelope_cache.get_or_generate(&payload);
    let reveal = broadcast_tx::Reveal::new(
        &envelope_keypair,
        &payload,
        network,
        action_hex,
        magic_bytes,
        change_script,
    )
    .map_err(BroadcastError::Setup)?;
    let amount = reveal
        .commit_amount(fee_rate)
        .map_err(BroadcastError::Setup)?;

    Ok((reveal.commit_address, amount))
}

/// Execute commit+reveal broadcast for a manual proposal (no orchestrator — no claim, no reporting).
#[allow(clippy::too_many_arguments)]
pub async fn broadcast_manual(
    broadcasters: &[std::sync::Arc<dyn TxBroadcaster>],
    asm_rpc_url: &str,
    magic_bytes: MagicBytes,
    network: Network,
    action_hex: &str,
    seq_no: u64,
    authority: &str,
    signatures: &[Signature],
    fee_rate: FeeRate,
    commit_funding: &dyn CommitFunding,
    reveal_change_spk: ScriptBuf,
    envelope_cache: &EnvelopeKeyCache,
) -> Result<(String, String), BroadcastError> {
    let auth = crate::domain::authority::Authority::from_wire(authority)
        .map_err(|e| BroadcastError::Setup(e.to_string()))?;
    let canonical_keys = asm_role_membership::ordered_keys_for_authority(asm_rpc_url, auth)
        .await
        .map_err(BroadcastError::Setup)?;

    let proxy_sigs: Vec<crate::domain::proposal::ProposalSignature> = signatures
        .iter()
        .map(|s| crate::domain::proposal::ProposalSignature {
            signer_pubkey: s.signer_pubkey.clone(),
            signature_hex: s.signature_hex.clone(),
        })
        .collect();

    let sighash = broadcast_tx::compute_sighash(seq_no, action_hex, network)
        .map_err(BroadcastError::Setup)?;

    let payload = broadcast_tx::build_signed_payload_bytes(
        seq_no,
        action_hex,
        &proxy_sigs,
        &canonical_keys,
        &sighash,
    )
    .map_err(BroadcastError::Setup)?;

    let envelope_keypair = envelope_cache.get_or_generate(&payload);
    let reveal = broadcast_tx::Reveal::new(
        &envelope_keypair,
        &payload,
        network,
        action_hex,
        magic_bytes,
        reveal_change_spk,
    )
    .map_err(BroadcastError::Setup)?;
    let (commit_tx, reveal_tx) = build_pair(commit_funding, reveal, &envelope_keypair, fee_rate)
        .await
        .map_err(BroadcastError::Setup)?;
    envelope_cache.evict(&payload);

    broadcast_bundle(broadcasters, commit_funding, &commit_tx, &reveal_tx).await?;

    Ok((
        commit_tx.compute_txid().to_string(),
        reveal_tx.compute_txid().to_string(),
    ))
}

/// Create a new action and store the creator's signature.
///
/// Mirrors PRD: `create_update_action(action, seq, sig)`.
///
/// Callers are responsible for encoding the action to SSZ hex before calling this
/// function (`infrastructure::action_codec::encode_hex`).
pub async fn create_update_action(
    client: &dyn OrchestratorClient,
    action_hex: &str,
    seq_no: u64,
    signature: &Signature,
    title: Option<String>,
) -> Result<Proposal, ProposalError> {
    let request = CreateProposalRequest {
        seq_no,
        action_hex: action_hex.to_string(),
        signer_pubkey: signature.signer_pubkey.clone(),
        signature_hex: signature.signature_hex.clone(),
        title,
    };

    let proposal = client.create_proposal(request).await?;
    if proposal.status == "pending" && orchestrator_quorum_reached(&proposal) {
        return transition_to_approved(client, &proposal.action_id).await;
    }
    Ok(proposal)
}

fn orchestrator_quorum_reached(proposal: &Proposal) -> bool {
    proposal.signatures.len() >= proposal.required_signatures as usize
}

/// Explicit pending → approved after quorum (P-012 / ADR-006).
pub async fn transition_to_approved(
    client: &dyn OrchestratorClient,
    action_id: &str,
) -> Result<Proposal, ProposalError> {
    let proposal = client
        .transition_to_approved(
            action_id,
            TransitionProposalRequest {
                proposal_status: "approved".to_string(),
            },
        )
        .await?;
    Ok(proposal)
}

/// Append an approval signature; when quorum is reached, persist `approved` on the orchestrator.
pub async fn approve_action(
    client: &dyn OrchestratorClient,
    action_id: &str,
    signature: &Signature,
) -> Result<Proposal, ProposalError> {
    let request = ApproveActionRequest {
        signer_pubkey: signature.signer_pubkey.clone(),
        signature_hex: signature.signature_hex.clone(),
    };

    let proposal = client.approve_action(action_id, request).await?;
    if proposal.status == "pending" && orchestrator_quorum_reached(&proposal) {
        return transition_to_approved(client, action_id).await;
    }
    Ok(proposal)
}

/// Create a Cancel proposal for an approved target and store the initiator's signature.
///
/// The orchestrator is idempotent: when a cancel proposal already exists for `target_action_id`
/// it is returned unchanged, without recording another signature.
///
/// Like `create_update_action`, when that first signature already satisfies quorum (effective
/// threshold 1) the explicit pending → approved transition is persisted here (P-012 / ADR-006) —
/// the orchestrator never transitions on its own.
///
/// Callers are responsible for encoding the cancel action to SSZ hex before calling this
/// function (`infrastructure::action_codec::encode_hex`).
pub async fn create_cancel_action(
    client: &dyn OrchestratorClient,
    target_action_id: &str,
    action_hex: &str,
    seq_no: u64,
    signature: &Signature,
) -> Result<Proposal, ProposalError> {
    let request = CreateCancelProposalRequest {
        seq_no,
        action_hex: action_hex.to_string(),
        signer_pubkey: signature.signer_pubkey.clone(),
        signature_hex: signature.signature_hex.clone(),
    };

    let proposal = client
        .create_cancel_proposal(target_action_id, request)
        .await?;
    // The cancel proposal carries its own action id — transitioning `target_action_id` here
    // would approve the very proposal being cancelled.
    if proposal.status == "pending" && orchestrator_quorum_reached(&proposal) {
        return transition_to_approved(client, &proposal.action_id).await;
    }
    Ok(proposal)
}

/// Fetch the action payload and details.
///
/// Mirrors PRD: `get_update_action(id)`.
pub async fn get_update_action(
    client: &dyn OrchestratorClient,
    action_id: &str,
) -> Result<Proposal, ProposalError> {
    let proposal = client.get_proposal(action_id).await?;
    Ok(proposal)
}

/// Pre-broadcast guard for a Cancel proposal: is its target action still queued on the ASM?
pub async fn get_cancel_target_status(
    client: &dyn OrchestratorClient,
    action_id: &str,
) -> Result<bool, ProposalError> {
    let status = client.get_cancel_target_status(action_id).await?;
    Ok(status.target_queued)
}

/// List proposals, optionally filtered by status.
pub async fn list_proposals(
    client: &dyn OrchestratorClient,
    status: Option<&str>,
) -> Result<Vec<Proposal>, ProposalError> {
    let proposals = client.list_proposals(status).await?;
    Ok(proposals)
}

/// The orchestrator's refusal when nothing is in flight to send another pair beside (#605). Before
/// signing, it means this send is an ordinary claim.
const NO_PAIR_IN_FLIGHT: &str = "no commit and reveal in flight to send another pair beside";

/// A 409 from the authority gate is one sentence. Any other 409 keeps its body:
/// "not approved" and "sequence already used" are different refusals.
fn claim_conflict_message(body: &str) -> String {
    const GATE: &str = "a broadcast for this authority is already in flight";
    // The orchestrator's refusals of another pair from the same signer (#605).
    const OWN_PAIR: &str = "you already sent a commit and reveal for this proposal";
    const PAIR_LIMIT: &str = "you already sent the most commit and reveal pairs allowed";
    if body.contains(GATE) {
        "A broadcast for this authority is already in flight.".to_string()
    } else if body.contains(OWN_PAIR) {
        "You already sent a commit and reveal for this proposal.".to_string()
    } else if body.contains(PAIR_LIMIT) {
        "You already sent the most commit and reveal pairs allowed for this proposal.".to_string()
    } else if body.contains(NO_PAIR_IN_FLIGHT) {
        "This proposal has no commit and reveal in flight to send yours beside.".to_string()
    } else {
        format!("broadcast already in progress: {body}")
    }
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::orchestrator_client::OrchestratorError;
    use crate::application::orchestrator_client::{
        CompleteOrchestratorAuthRequest, OrchestratorAuthChallenge, OrchestratorAuthSession,
        StartOrchestratorAuthRequest,
    };
    use crate::application::tx_broadcaster::tests::MockBroadcaster;
    use crate::domain::action::{Action, MultisigUpdate};
    use crate::domain::authority::Authority;
    use crate::domain::proposal::{Proposal as OrcProposal, ProposalSignature};
    use crate::domain::signer_id::SignerId;
    use crate::infrastructure::action_codec;
    use crate::infrastructure::node_broadcaster::NodeBroadcaster;
    use crate::infrastructure::signing;
    use bitcoin::secp256k1::{PublicKey, SecretKey, SECP256K1};
    use rand::rngs::OsRng;
    use std::num::NonZeroU8;
    use std::sync::{Arc, Mutex};

    // Helper: create broadcaster vec from a MockBtcRpc (wraps it in NodeBroadcaster).
    fn node_broadcasters(
        rpc: Arc<MockBtcRpc>,
    ) -> Vec<std::sync::Arc<dyn crate::application::tx_broadcaster::TxBroadcaster>> {
        vec![std::sync::Arc::new(NodeBroadcaster::new(
            rpc as Arc<dyn crate::infrastructure::bitcoin_rpc::BitcoinRpcClient>,
        ))]
    }

    // Helper: single always-ok mock broadcaster for tests that don't need RPC-level assertions.
    fn ok_broadcasters(
    ) -> Vec<std::sync::Arc<dyn crate::application::tx_broadcaster::TxBroadcaster>> {
        vec![std::sync::Arc::new(MockBroadcaster::ok("mock"))]
    }

    // ─── Test helpers ───────────────────────────────────────────────────────

    fn generate_test_keypair() -> (String, String) {
        let sk = SecretKey::new(&mut OsRng);
        let pk = PublicKey::from_secret_key(SECP256K1, &sk);
        (hex::encode(sk.secret_bytes()), hex::encode(pk.serialize()))
    }

    /// Builds a sample `Action::MultisigUpdate` via domain types only.
    fn demo_action() -> Action {
        let demo_bytes = [0x42u8; 32];
        let demo_sk = SecretKey::from_slice(&demo_bytes).expect("valid fixed key");
        let new_signer_pk = PublicKey::from_secret_key(SECP256K1, &demo_sk);
        let new_signer =
            SignerId::from_pubkey_hex(&hex::encode(new_signer_pk.serialize())).unwrap();
        Action::MultisigUpdate(MultisigUpdate {
            role: Authority::StrataAdmin,
            add_signers: vec![new_signer],
            remove_signers: vec![],
            new_threshold: NonZeroU8::new(2).expect("non-zero"),
        })
    }

    fn demo_action_hex() -> String {
        action_codec::encode_hex(&demo_action()).expect("encode ok")
    }

    /// Action with 4 keys — produces a payload large enough for taproot envelope (>= 126 bytes).
    fn large_demo_action_hex() -> String {
        let keys: Vec<SignerId> = (1u8..=4)
            .map(|i| {
                let mut seed = [0x42u8; 32];
                seed[0] = i;
                let sk = SecretKey::from_slice(&seed).expect("valid key");
                let pk = PublicKey::from_secret_key(SECP256K1, &sk);
                SignerId::from_pubkey_hex(&hex::encode(pk.serialize())).unwrap()
            })
            .collect();
        let action = Action::MultisigUpdate(MultisigUpdate {
            role: Authority::StrataAdmin,
            add_signers: keys,
            remove_signers: vec![],
            new_threshold: NonZeroU8::new(2).expect("non-zero"),
        });
        action_codec::encode_hex(&action).expect("encode ok")
    }

    fn sign_action(secret_key_hex: &str, seq_no: u64, action_hex: &str) -> Signature {
        let sighash =
            signing::compute_sighash(seq_no, action_hex, Network::Regtest).expect("sighash ok");
        let sig = signing::sign_sighash(secret_key_hex, &sighash.sighash_hex).expect("sign ok");
        Signature {
            signer_pubkey: sig.public_key_hex,
            signature_hex: sig.signature_hex,
        }
    }

    struct MockOrchestratorClient {
        last_create_request: Mutex<Option<CreateProposalRequest>>,
        last_approve_request: Mutex<Option<(String, ApproveActionRequest)>>,
        last_cancel_request: Mutex<Option<(String, CreateCancelProposalRequest)>>,
        transition_called: Mutex<bool>,
        last_transition_action_id: Mutex<Option<String>>,
        approve_signature_count: Mutex<usize>,
        claim_broadcast_called: Mutex<bool>,
        report_broadcast_called: Mutex<bool>,
        last_report_request:
            Mutex<Option<crate::application::orchestrator_client::ReportBroadcastProgressRequest>>,
        should_fail: bool,
        required_signatures: u16,
    }

    impl MockOrchestratorClient {
        fn new() -> Self {
            Self {
                last_create_request: Mutex::new(None),
                last_approve_request: Mutex::new(None),
                last_cancel_request: Mutex::new(None),
                transition_called: Mutex::new(false),
                last_transition_action_id: Mutex::new(None),
                approve_signature_count: Mutex::new(0),
                claim_broadcast_called: Mutex::new(false),
                report_broadcast_called: Mutex::new(false),
                last_report_request: Mutex::new(None),
                should_fail: false,
                required_signatures: 2,
            }
        }

        fn with_required_signatures(required_signatures: u16) -> Self {
            Self {
                required_signatures,
                ..Self::new()
            }
        }

        fn failing() -> Self {
            Self {
                last_create_request: Mutex::new(None),
                last_approve_request: Mutex::new(None),
                last_cancel_request: Mutex::new(None),
                transition_called: Mutex::new(false),
                last_transition_action_id: Mutex::new(None),
                approve_signature_count: Mutex::new(0),
                claim_broadcast_called: Mutex::new(false),
                report_broadcast_called: Mutex::new(false),
                last_report_request: Mutex::new(None),
                should_fail: true,
                required_signatures: 2,
            }
        }

        fn claim_broadcast_called(&self) -> bool {
            *self.claim_broadcast_called.lock().unwrap()
        }

        fn last_create_request(&self) -> Option<CreateProposalRequest> {
            self.last_create_request.lock().unwrap().take()
        }

        fn last_approve_request(&self) -> Option<(String, ApproveActionRequest)> {
            self.last_approve_request.lock().unwrap().take()
        }

        fn last_cancel_request(&self) -> Option<(String, CreateCancelProposalRequest)> {
            self.last_cancel_request.lock().unwrap().take()
        }
    }

    #[async_trait::async_trait]
    impl OrchestratorClient for MockOrchestratorClient {
        async fn auth_challenge(
            &self,
            _request: StartOrchestratorAuthRequest,
        ) -> Result<OrchestratorAuthChallenge, OrchestratorError> {
            Err(OrchestratorError::Request("not used in tests".to_string()))
        }

        async fn auth_verify(
            &self,
            _request: CompleteOrchestratorAuthRequest,
        ) -> Result<OrchestratorAuthSession, OrchestratorError> {
            Err(OrchestratorError::Request("not used in tests".to_string()))
        }

        async fn auth_logout(&self) -> Result<(), OrchestratorError> {
            Err(OrchestratorError::Request("not used in tests".to_string()))
        }

        async fn create_proposal(
            &self,
            request: CreateProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            let response = OrcProposal {
                action_id: format!("action_{}", request.seq_no),
                authority: Authority::StrataAdmin,
                seq_no: request.seq_no,
                action_hex: request.action_hex.clone(),
                title: None,
                status: "pending".to_string(),
                required_signatures: self.required_signatures,
                signatures: vec![ProposalSignature {
                    signer_pubkey: request.signer_pubkey.clone(),
                    signature_hex: request.signature_hex.clone(),
                }],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            };
            *self.last_create_request.lock().unwrap() = Some(request);
            Ok(response)
        }

        async fn check_broadcast_attempt(&self, _: &str) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }

        async fn register_broadcast_attempt(
            &self,
            _: &str,
            _: crate::application::orchestrator_client::RegisterBroadcastAttemptRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }

        async fn create_cancel_proposal(
            &self,
            target_action_id: &str,
            request: CreateCancelProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            // A `cancel_` prefix keeps the cancel proposal's own id distinguishable from the
            // target's `action_` id, so tests can prove which one the transition targets.
            let response = OrcProposal {
                action_id: format!("cancel_{}", request.seq_no),
                authority: Authority::StrataAdmin,
                seq_no: request.seq_no,
                action_hex: request.action_hex.clone(),
                title: None,
                status: "pending".to_string(),
                required_signatures: self.required_signatures,
                signatures: vec![ProposalSignature {
                    signer_pubkey: request.signer_pubkey.clone(),
                    signature_hex: request.signature_hex.clone(),
                }],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: Some(target_action_id.to_string()),
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            };
            *self.last_cancel_request.lock().unwrap() =
                Some((target_action_id.to_string(), request));
            Ok(response)
        }

        async fn get_proposal(&self, action_id: &str) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: "pending".to_string(),
                required_signatures: self.required_signatures,
                signatures: vec![],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }

        async fn get_cancel_target_status(
            &self,
            _action_id: &str,
        ) -> Result<
            crate::application::orchestrator_client::CancelTargetStatusResponse,
            OrchestratorError,
        > {
            Ok(
                crate::application::orchestrator_client::CancelTargetStatusResponse {
                    target_queued: true,
                },
            )
        }

        async fn approve_action(
            &self,
            action_id: &str,
            request: ApproveActionRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            *self.last_approve_request.lock().unwrap() = Some((action_id.to_string(), request));
            let mut count = self.approve_signature_count.lock().unwrap();
            *count += 1;
            let signatures = (0..*count)
                .map(|i| ProposalSignature {
                    signer_pubkey: format!("signer_{i}"),
                    signature_hex: format!("sig_{i}"),
                })
                .collect();
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: "pending".to_string(),
                required_signatures: self.required_signatures,
                signatures,
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }

        async fn transition_to_approved(
            &self,
            action_id: &str,
            _request: TransitionProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            *self.transition_called.lock().unwrap() = true;
            *self.last_transition_action_id.lock().unwrap() = Some(action_id.to_string());
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: "approved".to_string(),
                required_signatures: 2,
                signatures: vec![
                    ProposalSignature {
                        signer_pubkey: "signer_0".to_string(),
                        signature_hex: "sig_0".to_string(),
                    },
                    ProposalSignature {
                        signer_pubkey: "signer_1".to_string(),
                        signature_hex: "sig_1".to_string(),
                    },
                ],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }

        async fn list_proposals(
            &self,
            _status: Option<&str>,
        ) -> Result<Vec<OrcProposal>, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            Ok(vec![OrcProposal {
                action_id: "action_1".to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: "pending".to_string(),
                required_signatures: self.required_signatures,
                signatures: vec![],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            }])
        }

        async fn get_next_seq_no(&self) -> Result<u64, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            Ok(1)
        }

        async fn claim_broadcast(&self, action_id: &str) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            *self.claim_broadcast_called.lock().unwrap() = true;
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: "approved".to_string(),
                required_signatures: 2,
                signatures: vec![],
                broadcast_status: "commit_broadcasted".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }

        async fn report_broadcast_progress(
            &self,
            action_id: &str,
            request: crate::application::orchestrator_client::ReportBroadcastProgressRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            if self.should_fail {
                return Err(OrchestratorError::Backend {
                    status: 500,
                    message: "mock error".to_string(),
                });
            }
            *self.report_broadcast_called.lock().unwrap() = true;
            *self.last_report_request.lock().unwrap() = Some(request.clone());
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: demo_action_hex(),
                title: None,
                status: request
                    .proposal_status
                    .unwrap_or_else(|| "approved".to_string()),
                required_signatures: 2,
                signatures: vec![],
                broadcast_status: request.broadcast_status,
                commit_txid: request.commit_txid,
                reveal_txid: request.reveal_txid,
                broadcast_error: request.broadcast_error,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }
    }

    // ─── Tests ──────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn test_create_update_action() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let result = create_update_action(&mock, &action_hex, 1, &sig, None)
            .await
            .expect("should succeed");

        assert_eq!(result.action_id, "action_1");
        assert_eq!(result.status, "pending");
        assert_eq!(result.signatures.len(), 1);
        assert_eq!(result.signatures[0].signer_pubkey, sig.signer_pubkey);

        let req = mock.last_create_request().expect("request sent");
        assert_eq!(req.seq_no, 1);
        assert_eq!(req.action_hex, action_hex);
    }

    #[tokio::test]
    async fn test_create_at_quorum_calls_transition() {
        let mock = MockOrchestratorClient::with_required_signatures(1);
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let result = create_update_action(&mock, &action_hex, 1, &sig, None)
            .await
            .expect("should succeed");

        assert_eq!(result.status, "approved");
        assert!(*mock.transition_called.lock().unwrap());
    }

    #[tokio::test]
    async fn test_create_cancel_at_quorum_calls_transition() {
        let mock = MockOrchestratorClient::with_required_signatures(1);
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 7, &action_hex);

        let result = create_cancel_action(&mock, "action_target", &action_hex, 7, &sig)
            .await
            .expect("should succeed");

        assert_eq!(result.status, "approved");
        assert!(*mock.transition_called.lock().unwrap());
        // The transition must target the cancel proposal, never the proposal being cancelled.
        assert_eq!(
            mock.last_transition_action_id.lock().unwrap().as_deref(),
            Some("cancel_7")
        );
    }

    #[tokio::test]
    async fn test_create_cancel_below_quorum_stays_pending() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 7, &action_hex);

        let result = create_cancel_action(&mock, "action_target", &action_hex, 7, &sig)
            .await
            .expect("should succeed");

        assert_eq!(result.status, "pending");
        assert_eq!(result.signatures.len(), 1);
        assert_eq!(result.target_action_id.as_deref(), Some("action_target"));
        assert!(!*mock.transition_called.lock().unwrap());

        let (target, req) = mock.last_cancel_request().expect("request sent");
        assert_eq!(target, "action_target");
        assert_eq!(req.seq_no, 7);
        assert_eq!(req.action_hex, action_hex);
        assert_eq!(req.signer_pubkey, sig.signer_pubkey);
    }

    #[tokio::test]
    async fn test_create_cancel_backend_error_propagates() {
        let mock = MockOrchestratorClient::failing();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 7, &action_hex);

        let result = create_cancel_action(&mock, "action_target", &action_hex, 7, &sig).await;

        assert!(matches!(
            result.unwrap_err(),
            ProposalError::Orchestrator(_)
        ));
    }

    #[tokio::test]
    async fn test_approve_action() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let result = approve_action(&mock, "action_1", &sig)
            .await
            .expect("should succeed");

        assert_eq!(result.action_id, "action_1");
        assert_eq!(result.status, "pending");

        let (action_id, req) = mock.last_approve_request().expect("request sent");
        assert_eq!(action_id, "action_1");
        assert_eq!(req.signer_pubkey, sig.signer_pubkey);
        assert!(!*mock.transition_called.lock().unwrap());
    }

    #[tokio::test]
    async fn test_approve_at_quorum_calls_transition() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let _first = approve_action(&mock, "action_1", &sig)
            .await
            .expect("first approve");
        assert!(!*mock.transition_called.lock().unwrap());

        let result = approve_action(&mock, "action_1", &sig)
            .await
            .expect("quorum approve");
        assert_eq!(result.status, "approved");
        assert!(*mock.transition_called.lock().unwrap());
    }

    #[tokio::test]
    async fn test_get_update_action() {
        let mock = MockOrchestratorClient::new();

        let result = get_update_action(&mock, "action_1")
            .await
            .expect("should succeed");

        assert_eq!(result.action_id, "action_1");
        assert_eq!(result.authority, Authority::StrataAdmin);
    }

    #[tokio::test]
    async fn test_create_then_get_consistent() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let created = create_update_action(&mock, &action_hex, 1, &sig, None)
            .await
            .expect("should succeed");

        let detail = get_update_action(&mock, &created.action_id)
            .await
            .expect("should succeed");

        assert_eq!(created.authority, detail.authority);
        assert_eq!(created.seq_no, detail.seq_no);
    }

    #[tokio::test]
    async fn test_signature_is_verifiable() {
        let mock = MockOrchestratorClient::new();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let _result = create_update_action(&mock, &action_hex, 1, &sig, None)
            .await
            .expect("should succeed");

        let req = mock.last_create_request().expect("request sent");
        let sighash =
            signing::compute_sighash(1, &action_hex, Network::Regtest).expect("sighash ok");
        let verify = signing::verify_threshold(
            &[req.signer_pubkey],
            1,
            &[req.signature_hex],
            &sighash.sighash_hex,
        )
        .expect("verify ok");

        assert!(verify.valid);
    }

    #[tokio::test]
    async fn test_create_backend_error_propagates() {
        let mock = MockOrchestratorClient::failing();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let result = create_update_action(&mock, &action_hex, 1, &sig, None).await;

        assert!(matches!(
            result.unwrap_err(),
            ProposalError::Orchestrator(_)
        ));
    }

    #[tokio::test]
    async fn test_approve_backend_error_propagates() {
        let mock = MockOrchestratorClient::failing();
        let (sk, _pk) = generate_test_keypair();
        let action_hex = demo_action_hex();
        let sig = sign_action(&sk, 1, &action_hex);

        let result = approve_action(&mock, "action_1", &sig).await;

        assert!(matches!(
            result.unwrap_err(),
            ProposalError::Orchestrator(_)
        ));
    }

    #[tokio::test]
    async fn test_list_proposals() {
        let mock = MockOrchestratorClient::new();
        let proposals = list_proposals(&mock, Some("pending"))
            .await
            .expect("should succeed");
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].action_id, "action_1");
    }

    #[tokio::test]
    async fn test_claim_broadcast_coordination() {
        let mock = MockOrchestratorClient::new();
        let proposal = mock.claim_broadcast("action_42").await.expect("claim ok");
        assert!(mock.claim_broadcast_called());
        assert_eq!(proposal.action_id, "action_42");
        assert_eq!(proposal.status, "approved");
    }

    // ─── Acceptance test: CommitFunding abstraction is used ─────────────────

    #[derive(Default)]
    struct SpyCommitFunding {
        build_signed_commit_called: Mutex<bool>,
        captured_commit_address: Mutex<Option<String>>,
        /// Txid of the commit handed back, so tests can match the reservation calls.
        built_txid: Mutex<Option<bitcoin::Txid>>,
        released: Mutex<Vec<bitcoin::Txid>>,
        recorded: Mutex<Vec<bitcoin::Txid>>,
        /// The signer refuses (e.g. rejected on device): no commit is produced.
        signer_rejects: bool,
        /// The commit pays somewhere else, so the reveal cannot be built on top of it.
        pays_elsewhere: bool,
    }

    impl SpyCommitFunding {
        fn new(_txid: &str) -> Self {
            Self::default()
        }

        fn rejecting() -> Self {
            Self {
                signer_rejects: true,
                ..Self::default()
            }
        }

        fn paying_elsewhere() -> Self {
            Self {
                pays_elsewhere: true,
                ..Self::default()
            }
        }

        fn built_txid(&self) -> bitcoin::Txid {
            self.built_txid.lock().unwrap().expect("a commit was built")
        }

        fn released(&self) -> Vec<bitcoin::Txid> {
            self.released.lock().unwrap().clone()
        }

        fn recorded(&self) -> Vec<bitcoin::Txid> {
            self.recorded.lock().unwrap().clone()
        }

        fn was_called(&self) -> bool {
            *self.build_signed_commit_called.lock().unwrap()
        }

        /// The exact commit address string the broadcast funded (the real, on-network address).
        fn funded_commit_address(&self) -> Option<String> {
            self.captured_commit_address.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl crate::application::commit_funding::CommitFunding for SpyCommitFunding {
        async fn build_signed_commit(
            &self,
            commit_address: &bitcoin::Address,
            amount_sats: u64,
            fee_rate: FeeRate,
        ) -> Result<
            (bitcoin::Transaction, u64),
            crate::application::commit_funding::CommitFundingError,
        > {
            *self.build_signed_commit_called.lock().unwrap() = true;
            *self.captured_commit_address.lock().unwrap() = Some(commit_address.to_string());
            if self.signer_rejects {
                return Err(
                    crate::application::commit_funding::CommitFundingError::AdminWallet(
                        "Request rejected on device".to_string(),
                    ),
                );
            }
            use bitcoin::{absolute::LockTime, transaction::Version, Transaction, TxIn, TxOut};
            let script_pubkey = if self.pays_elsewhere {
                ScriptBuf::new_op_return([0u8; 4])
            } else {
                commit_address.script_pubkey()
            };
            let tx = Transaction {
                version: Version::TWO,
                lock_time: LockTime::ZERO,
                input: vec![TxIn::default()],
                output: vec![TxOut {
                    value: bitcoin::Amount::from_sat(amount_sats),
                    script_pubkey,
                }],
            };
            *self.built_txid.lock().unwrap() = Some(tx.compute_txid());
            let fee = fee_rate.fee_sats(tx.vsize() as u64).unwrap();
            Ok((tx, fee))
        }

        fn release(&self, commit_txid: bitcoin::Txid) {
            self.released.lock().unwrap().push(commit_txid);
        }

        fn track_unsettled(&self, _commit: &bitcoin::Transaction) {}

        async fn record_broadcast(&self, tx: &bitcoin::Transaction) {
            self.recorded.lock().unwrap().push(tx.compute_txid());
        }
    }

    /// MockBitcoinRpcClient: configurable submit_package result and call counters.
    struct MockBtcRpc {
        submit_package_result: Result<(), crate::infrastructure::bitcoin_rpc::RpcError>,
        send_raw_transaction_call_count: Mutex<u32>,
        get_raw_transaction_call_count: Mutex<u32>,
        /// Confirmations returned by `get_transaction_confirmations` (default 1).
        confirmations: u32,
    }

    impl MockBtcRpc {
        fn new(_commit_txid: &str) -> Self {
            Self {
                submit_package_result: Ok(()),
                send_raw_transaction_call_count: Mutex::new(0),
                get_raw_transaction_call_count: Mutex::new(0),
                confirmations: 1,
            }
        }

        fn with_submit_package_error(err: &str) -> Self {
            Self {
                submit_package_result: Err(crate::infrastructure::bitcoin_rpc::RpcError::answered(
                    None, err,
                )),
                send_raw_transaction_call_count: Mutex::new(0),
                get_raw_transaction_call_count: Mutex::new(0),
                confirmations: 1,
            }
        }

        fn send_raw_transaction_call_count(&self) -> u32 {
            *self.send_raw_transaction_call_count.lock().unwrap()
        }

        fn get_raw_transaction_call_count(&self) -> u32 {
            *self.get_raw_transaction_call_count.lock().unwrap()
        }
    }

    #[async_trait::async_trait]
    impl crate::infrastructure::bitcoin_rpc::BitcoinRpcClient for MockBtcRpc {
        async fn send_raw_transaction(
            &self,
            _: &str,
        ) -> Result<String, crate::infrastructure::bitcoin_rpc::RpcError> {
            *self.send_raw_transaction_call_count.lock().unwrap() += 1;
            Ok("reveal-txid-mock".to_string())
        }

        async fn get_transaction_confirmations(&self, _txid: &str) -> Result<u32, String> {
            Ok(self.confirmations)
        }

        async fn get_raw_transaction(&self, _txid: &str) -> Result<bitcoin::Transaction, String> {
            *self.get_raw_transaction_call_count.lock().unwrap() += 1;
            use bitcoin::{absolute::LockTime, transaction::Version, Transaction, TxIn, TxOut};
            Ok(Transaction {
                version: Version::TWO,
                lock_time: LockTime::ZERO,
                input: vec![TxIn::default()],
                output: vec![TxOut {
                    value: bitcoin::Amount::from_sat(10_000),
                    script_pubkey: bitcoin::ScriptBuf::new(),
                }],
            })
        }

        async fn submit_package(
            &self,
            _: &[String],
        ) -> Result<(), crate::infrastructure::bitcoin_rpc::RpcError> {
            self.submit_package_result.clone()
        }

        async fn get_block_count(&self) -> Result<u64, String> {
            Ok(0)
        }

        async fn get_transaction_depth(
            &self,
            _: &str,
        ) -> Result<u32, crate::infrastructure::bitcoin_rpc::RpcError> {
            Ok(self.confirmations)
        }

        async fn estimate_smart_fee_sat_per_kvb(&self, _: u16) -> Result<u64, String> {
            Ok(1_000)
        }

        async fn min_relay_sat_per_kvb(&self) -> Result<u64, String> {
            Ok(1_000)
        }
    }

    /// Minimal orchestrator mock that returns an action large enough for the taproot envelope.
    ///
    /// Records every `report_broadcast_progress` request so tests can assert which broadcast
    /// statuses were (or were not) reported.
    #[derive(Default)]
    struct MockOrchestratorClientLargeAction {
        reports:
            Mutex<Vec<crate::application::orchestrator_client::ReportBroadcastProgressRequest>>,
        /// Progress reports with these statuses are recorded and then refused.
        failing_statuses: Vec<&'static str>,
        /// Shared with a probe broadcaster to assert ordering across both ports.
        events: Option<std::sync::Arc<Mutex<Vec<String>>>>,
        /// `get_proposal` answers with this `(broadcast_status, reveal_txid)` when set.
        row: Option<(&'static str, String)>,
        /// Whether `claim_broadcast` was called.
        claimed: Mutex<bool>,
        /// Every pair registered beside one in flight (#605).
        registered:
            Mutex<Vec<crate::application::orchestrator_client::RegisterBroadcastAttemptRequest>>,
        /// `register_broadcast_attempt` answers 409 with this body when set.
        refuse_registration: Option<&'static str>,
        /// `check_broadcast_attempt` answers 409 with this body when set.
        refuse_check: Option<&'static str>,
        /// Whether `check_broadcast_attempt` was called.
        checked: Mutex<bool>,
        /// This many registrations are kept and then answered with a transport error, as when
        /// the orchestrator committed but the response was lost.
        lost_registrations: Mutex<u32>,
        /// When set, a progress report is recorded and the response tracks this reveal instead
        /// of the one the report named (#605).
        tracked_reveal: Option<&'static str>,
        /// When set, the response carries this broadcast status instead of the reported one, as
        /// when the orchestrator records a `reveal_confirmed` as `reveal_broadcasted` (#605).
        written_status: Option<&'static str>,
    }

    impl MockOrchestratorClientLargeAction {
        fn new() -> Self {
            Self::default()
        }

        /// Every progress report is refused (orchestrator unreachable).
        fn with_failing_reports() -> Self {
            Self::with_failing_report_of(&["commit_broadcasted", "reveal_broadcasted", "failed"])
        }

        fn with_failing_report_of(statuses: &[&'static str]) -> Self {
            Self {
                failing_statuses: statuses.to_vec(),
                ..Self::default()
            }
        }

        fn reports(
            &self,
        ) -> Vec<crate::application::orchestrator_client::ReportBroadcastProgressRequest> {
            self.reports.lock().unwrap().clone()
        }

        fn reported_statuses(&self) -> Vec<String> {
            self.reports
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.broadcast_status.clone())
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl OrchestratorClient for MockOrchestratorClientLargeAction {
        async fn auth_challenge(
            &self,
            _: crate::application::orchestrator_client::StartOrchestratorAuthRequest,
        ) -> Result<
            crate::application::orchestrator_client::OrchestratorAuthChallenge,
            OrchestratorError,
        > {
            unimplemented!()
        }
        async fn auth_verify(
            &self,
            _: crate::application::orchestrator_client::CompleteOrchestratorAuthRequest,
        ) -> Result<
            crate::application::orchestrator_client::OrchestratorAuthSession,
            OrchestratorError,
        > {
            unimplemented!()
        }
        async fn auth_logout(&self) -> Result<(), OrchestratorError> {
            unimplemented!()
        }
        async fn create_proposal(
            &self,
            _: CreateProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }
        async fn get_proposal(&self, action_id: &str) -> Result<OrcProposal, OrchestratorError> {
            let registered = self
                .registered
                .lock()
                .unwrap()
                .last()
                .map(|pair| pair.reveal_txid.clone());
            let (broadcast_status, reveal_txid) = match (&self.row, registered) {
                (Some((status, reveal_txid)), _) => (status.to_string(), Some(reveal_txid.clone())),
                // A registration that landed, its answer lost or not, is the row's pair.
                (None, Some(reveal_txid)) => ("commit_broadcasted".to_string(), Some(reveal_txid)),
                (None, None) => ("idle".to_string(), None),
            };
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: large_demo_action_hex(),
                title: None,
                status: "approved".to_string(),
                required_signatures: 2,
                signatures: vec![],
                broadcast_status,
                commit_txid: None,
                reveal_txid,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }
        async fn get_cancel_target_status(
            &self,
            _action_id: &str,
        ) -> Result<
            crate::application::orchestrator_client::CancelTargetStatusResponse,
            OrchestratorError,
        > {
            Ok(
                crate::application::orchestrator_client::CancelTargetStatusResponse {
                    target_queued: true,
                },
            )
        }
        async fn approve_action(
            &self,
            _: &str,
            _: ApproveActionRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }
        async fn transition_to_approved(
            &self,
            _: &str,
            _: TransitionProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }
        async fn list_proposals(
            &self,
            _: Option<&str>,
        ) -> Result<Vec<OrcProposal>, OrchestratorError> {
            unimplemented!()
        }
        async fn get_next_seq_no(&self) -> Result<u64, OrchestratorError> {
            unimplemented!()
        }
        async fn claim_broadcast(&self, action_id: &str) -> Result<OrcProposal, OrchestratorError> {
            *self.claimed.lock().unwrap() = true;
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: large_demo_action_hex(),
                title: None,
                status: "approved".to_string(),
                required_signatures: 2,
                signatures: vec![],
                broadcast_status: "idle".to_string(),
                commit_txid: None,
                reveal_txid: None,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }
        async fn report_broadcast_progress(
            &self,
            action_id: &str,
            request: crate::application::orchestrator_client::ReportBroadcastProgressRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            self.reports.lock().unwrap().push(request.clone());
            if let Some(events) = &self.events {
                events
                    .lock()
                    .unwrap()
                    .push(format!("report:{}", request.broadcast_status));
            }
            if self
                .failing_statuses
                .contains(&request.broadcast_status.as_str())
            {
                return Err(OrchestratorError::Backend {
                    status: 503,
                    message: "orchestrator unavailable".to_string(),
                });
            }
            let reveal_txid = self
                .tracked_reveal
                .map(str::to_string)
                .or(request.reveal_txid);
            Ok(OrcProposal {
                action_id: action_id.to_string(),
                authority: Authority::StrataAdmin,
                seq_no: 1,
                action_hex: large_demo_action_hex(),
                title: None,
                status: "approved".to_string(),
                required_signatures: 2,
                signatures: vec![],
                broadcast_status: self
                    .written_status
                    .map(str::to_string)
                    .unwrap_or(request.broadcast_status),
                commit_txid: request.commit_txid,
                reveal_txid,
                broadcast_error: None,
                target_action_id: None,
                activation_height: None,
                update_id_in_queue: None,
                created_at: 0,
                updated_at: 0,
                expires_at: None,
                cancel_proposal: None,
                is_cancelable: false,
                broadcast_claim_stale: false,
                broadcast_attempts: None,
            })
        }
        async fn check_broadcast_attempt(
            &self,
            action_id: &str,
        ) -> Result<OrcProposal, OrchestratorError> {
            *self.checked.lock().unwrap() = true;
            if let Some(body) = self.refuse_check {
                return Err(OrchestratorError::Backend {
                    status: 409,
                    message: body.to_string(),
                });
            }
            self.get_proposal(action_id).await
        }
        async fn register_broadcast_attempt(
            &self,
            action_id: &str,
            request: crate::application::orchestrator_client::RegisterBroadcastAttemptRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            if let Some(body) = self.refuse_registration {
                return Err(OrchestratorError::Backend {
                    status: 409,
                    message: body.to_string(),
                });
            }
            self.registered.lock().unwrap().push(request.clone());
            let lost = {
                let mut remaining = self.lost_registrations.lock().unwrap();
                let lost = *remaining > 0;
                *remaining = remaining.saturating_sub(1);
                lost
            };
            if lost {
                return Err(OrchestratorError::Request("connection reset".to_string()));
            }
            self.get_proposal(action_id).await
        }
        async fn create_cancel_proposal(
            &self,
            _: &str,
            _: crate::application::orchestrator_client::CreateCancelProposalRequest,
        ) -> Result<OrcProposal, OrchestratorError> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn broadcast_commit_uses_commit_funding_abstraction() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let commit_txid = "spy-commit-txid-abc123";
        let spy = SpyCommitFunding::new(commit_txid);
        let mock_rpc = Arc::new(MockBtcRpc::new(commit_txid));
        let mock_client = MockOrchestratorClientLargeAction::new();
        let magic_bytes = MagicBytes::new([0x62, 0x74, 0x00, 0x00]);
        let reveal_change_spk = ScriptBuf::new();

        let _result = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            magic_bytes,
            Network::Regtest,
            "action-1",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            reveal_change_spk,
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await;

        assert!(
            spy.was_called(),
            "CommitFunding::build_signed_commit must be called to fund the commit (Admin Wallet path)"
        );
        assert_eq!(
            mock_rpc.get_raw_transaction_call_count(),
            0,
            "get_raw_transaction must never be called in the new pre-sign flow"
        );
    }

    #[tokio::test]
    async fn submit_package_path_never_calls_send_raw_transaction() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_rpc = Arc::new(MockBtcRpc::new("ignored")); // submit_package returns Ok(())
        let mock_client = MockOrchestratorClientLargeAction::new();
        let magic_bytes = MagicBytes::new([0x62, 0x74, 0x00, 0x00]);
        let broadcasters = node_broadcasters(Arc::clone(&mock_rpc));

        let result = submit_commit_then_reveal(
            &mock_client,
            &broadcasters,
            "mock://asm-membership",
            magic_bytes,
            Network::Regtest,
            "action-submit-package",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await;

        assert!(result.is_ok(), "broadcast should succeed: {result:?}");
        assert_eq!(
            mock_rpc.send_raw_transaction_call_count(),
            0,
            "send_raw_transaction must not be called when submit_package succeeds"
        );
    }

    #[tokio::test]
    async fn sequential_fallback_when_submit_package_returns_unknown_method() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_rpc = Arc::new(MockBtcRpc::with_submit_package_error("Method not found"));
        let mock_client = MockOrchestratorClientLargeAction::new();
        let magic_bytes = MagicBytes::new([0x62, 0x74, 0x00, 0x00]);
        // NodeBroadcaster will use the MockBtcRpc — submit_package fails → sequential fallback
        let broadcasters = node_broadcasters(Arc::clone(&mock_rpc));

        let result = submit_commit_then_reveal(
            &mock_client,
            &broadcasters,
            "mock://asm-membership",
            magic_bytes,
            Network::Regtest,
            "action-fallback",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await;

        assert!(result.is_ok(), "fallback should succeed: {result:?}");
        assert_eq!(
            mock_rpc.send_raw_transaction_call_count(),
            2,
            "send_raw_transaction must be called exactly twice (commit then reveal) in sequential fallback"
        );
    }

    /// Regression (RCA: getnewaddress "wallet does not exist or is not loaded").
    ///
    /// The production broadcast path must NOT advance the chain and must NOT depend on a
    /// bitcoind Core wallet. Previously Step 8 called `mine_blocks(1)` → `getnewaddress`
    /// on `/wallet/asm-runner`, which fails whenever that wallet is not loaded. Mining is
    /// now delegated to the dev faucet/harness. This test proves the broadcast on regtest
    /// succeeds using ONLY node-level RPCs (the `mine_blocks`/`get_new_address` methods no
    /// longer exist on `BitcoinRpcClient`, so the regression is also compiler-enforced).
    #[tokio::test]
    async fn broadcast_on_regtest_does_not_mine_blocks() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction::new();
        let magic_bytes = MagicBytes::new([0x62, 0x74, 0x00, 0x00]);

        let result = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            magic_bytes,
            Network::Regtest,
            "action-reporting",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await;

        assert!(
            result.is_ok(),
            "broadcast on regtest must succeed without mining / wallet RPC: {result:?}"
        );
    }

    // ─── submit / await split tests ──────────────────────────────────────────

    /// `submit_commit_then_reveal` returns after reporting `reveal_broadcasted` and never
    /// waits for or reports a confirmation.
    #[tokio::test]
    async fn submit_returns_at_reveal_broadcasted_without_confirming() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction::new();
        let magic_bytes = MagicBytes::new([0x62, 0x74, 0x00, 0x00]);

        let result = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            magic_bytes,
            Network::Regtest,
            "action-submit-only",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await;

        assert!(result.is_ok(), "submit should succeed: {result:?}");
        let statuses = mock_client.reported_statuses();
        assert_eq!(statuses, vec!["commit_broadcasted", "reveal_broadcasted"]);
        assert!(
            !statuses
                .iter()
                .any(|s| s == "reveal_confirmed" || s == "failed"),
            "submit must not report reveal_confirmed or failed: {statuses:?}"
        );
    }

    /// #605: beside another signer's pair in flight, the send registers its own pair instead of
    /// claiming, and from there reports like any other send.
    #[tokio::test]
    async fn an_additional_pair_is_registered_not_claimed() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction::new();

        let (commit_txid, reveal_txid) = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-additional",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .expect("the additional pair is sent");

        assert!(
            !*mock_client.claimed.lock().unwrap(),
            "no claim beside a pair in flight"
        );
        let registered = mock_client.registered.lock().unwrap().clone();
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].commit_txid, commit_txid);
        assert_eq!(registered[0].reveal_txid, reveal_txid);
        assert_eq!(mock_client.reported_statuses(), vec!["reveal_broadcasted"]);
    }

    /// #605: a registration the orchestrator kept but whose response was lost is retried with the
    /// same pair, and the send goes on. Without the retry the row would track a pair nobody sent.
    #[tokio::test]
    async fn a_lost_registration_is_retried_with_the_same_pair() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            lost_registrations: Mutex::new(1),
            ..MockOrchestratorClientLargeAction::default()
        };

        let (commit_txid, reveal_txid) = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-lost",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .expect("the retried registration lets the pair be sent");

        let registered: Vec<(String, String)> = mock_client
            .registered
            .lock()
            .unwrap()
            .iter()
            .map(|r| (r.commit_txid.clone(), r.reveal_txid.clone()))
            .collect();
        assert_eq!(
            registered,
            vec![(commit_txid.clone(), reveal_txid.clone()); 2],
            "the same pair, registered twice"
        );
        assert_eq!(mock_client.reported_statuses(), vec!["reveal_broadcasted"]);
    }

    /// #605: a refused registration leaves the row to the signer whose pair it tracks — nothing is
    /// broadcast, and no `failed` overwrites their pair.
    #[tokio::test]
    async fn a_refused_additional_pair_reports_nothing() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            refuse_registration: Some(
                r#"{"error":"conflict: you already sent a commit and reveal for this proposal","errorCode":"conflict"}"#,
            ),
            ..MockOrchestratorClientLargeAction::default()
        };

        let err = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-refused",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(&err, BroadcastError::RegistrationFailed { source, .. }
                if matches!(source.as_ref(), BroadcastError::Setup(message) if message == "You already sent a commit and reveal for this proposal.")),
            "{err:?}"
        );
        assert!(
            mock_client.reported_statuses().is_empty(),
            "no report on a row that is not ours"
        );
    }

    /// #605: the pre-check refuses before anything is signed: no commit is built, nothing is
    /// registered or reported.
    #[tokio::test]
    async fn a_refused_pre_check_signs_nothing() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            refuse_check: Some(
                r#"{"error":"conflict: you already sent a commit and reveal for this proposal","errorCode":"conflict"}"#,
            ),
            ..MockOrchestratorClientLargeAction::default()
        };

        let err = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-pre-check",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(&err, BroadcastError::Setup(m) if m == "You already sent a commit and reveal for this proposal."),
            "{err:?}"
        );
        assert!(spy.released().is_empty(), "no commit was built");
        assert!(mock_client.registered.lock().unwrap().is_empty());
        assert!(mock_client.reported_statuses().is_empty());
        assert!(!*mock_client.claimed.lock().unwrap());
    }

    /// #605: the screen offered another pair, but the pair in flight is gone by the time the
    /// signer sends. The send claims the row instead of signing a pair the orchestrator refuses.
    #[tokio::test]
    async fn with_no_pair_in_flight_the_additional_pair_becomes_a_claim() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            refuse_check: Some(
                r#"{"error":"conflict: this proposal has no commit and reveal in flight to send another pair beside","errorCode":"conflict"}"#,
            ),
            ..MockOrchestratorClientLargeAction::default()
        };

        submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-now-a-claim",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .expect("sent as a claim");

        assert!(*mock_client.claimed.lock().unwrap());
        assert!(mock_client.registered.lock().unwrap().is_empty());
        assert_eq!(
            mock_client.reported_statuses(),
            vec!["commit_broadcasted", "reveal_broadcasted"]
        );
    }

    /// #605: beside another pair, a registration whose answer never came back may have landed.
    /// `failed` names this pair, so the orchestrator undoes it only if it is the one tracked.
    #[tokio::test]
    async fn an_unanswered_registration_reports_failed_naming_the_pair() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            lost_registrations: Mutex::new(REPORT_ATTEMPTS),
            ..MockOrchestratorClientLargeAction::default()
        };

        let err = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-unanswered",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(&err, BroadcastError::RegistrationFailed { source, .. } if matches!(source.as_ref(), BroadcastError::Orchestrator(_))),
            "{err:?}"
        );
        let registered = mock_client.registered.lock().unwrap().clone();
        let reports = mock_client.reports();
        assert_eq!(mock_client.reported_statuses(), vec!["failed"]);
        assert_eq!(
            reports[0].reveal_txid.as_deref(),
            Some(registered[0].reveal_txid.as_str())
        );
        assert!(spy.recorded().is_empty(), "nothing was broadcast");
    }

    /// #605: a registration that got no answer and did not land leaves the row on another pair, or
    /// on another signer's empty claim. `failed` is not reported: that row is not ours.
    #[tokio::test]
    async fn an_unanswered_registration_that_did_not_land_reports_nothing() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            row: Some(("commit_broadcasted", "someone-else".to_string())),
            lost_registrations: Mutex::new(REPORT_ATTEMPTS),
            ..MockOrchestratorClientLargeAction::default()
        };

        let err = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-not-landed",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::AdditionalPair,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(&err, BroadcastError::RegistrationFailed { source, .. } if matches!(source.as_ref(), BroadcastError::Orchestrator(_))),
            "{err:?}"
        );
        assert!(mock_client.reported_statuses().is_empty());
    }

    /// #605: the pre-registration answer is 200 but the row tracks another reveal (an import
    /// tagged the empty claim first). Broadcasting would put a pair on the network that the
    /// orchestrator will never follow, so the send stops and reports nothing.
    #[tokio::test]
    async fn a_preregistration_the_row_did_not_keep_is_not_broadcast() {
        use bitcoin::{Network, ScriptBuf};
        use strata_l1_txfmt::MagicBytes;

        let spy = SpyCommitFunding::new("ignored");
        let mock_client = MockOrchestratorClientLargeAction {
            tracked_reveal: Some("cc"),
            ..MockOrchestratorClientLargeAction::default()
        };

        let err = submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-ignored",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(&err, BroadcastError::RegistrationFailed { source, .. } if matches!(source.as_ref(), BroadcastError::PairNotRegistered)),
            "{err:?}"
        );
        assert_eq!(
            mock_client.reported_statuses(),
            vec!["commit_broadcasted"],
            "the ignored pre-registration is not retried, and nothing is reported failed"
        );
        assert!(
            spy.recorded().is_empty(),
            "the commit was not recorded as broadcast"
        );
        assert_eq!(spy.released().len(), 1, "the reserved coins are released");
    }

    /// REGRESSION (issue #382): the commit address shown in the broadcast preview must equal
    /// the commit address actually funded/signed. Before the shared `EnvelopeKeyCache`, the
    /// preview and the broadcast each minted their own random ephemeral keypair, so the address
    /// the signer confirmed on a hardware wallet never matched the app — defeating on-device
    /// verification. With one cache across both calls (same payload → same keypair), the two
    /// addresses are identical (modulo the HRP the device renders — see issue #401).
    #[tokio::test]
    async fn preview_and_broadcast_commit_address_match() {
        use crate::infrastructure::hw_wallet::hw_psbt_signer::HwDeviceType;
        use bitcoin::{Address, Network, ScriptBuf};
        use std::str::FromStr;
        use strata_l1_txfmt::MagicBytes;

        let cache = crate::infrastructure::admin_wallet::EnvelopeKeyCache::default();
        let mock_client = MockOrchestratorClientLargeAction::new();
        let fee_rate = crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000);

        // 1. Preview — what the UI shows as "COMMIT TX PREVIEW" (device-facing HRP).
        let (address, _) = prepare_broadcast_bundle(
            &mock_client,
            "mock://asm-membership",
            Network::Regtest,
            "action-match",
            fee_rate,
            &cache,
            MagicBytes::new(*b"ALPN"),
            ScriptBuf::new(),
        )
        .await
        .expect("preview ok");
        let preview_address = broadcast_tx::device_facing_commit_address(
            &address,
            Network::Regtest,
            Some(HwDeviceType::Trezor),
        );

        // 2. Broadcast — the spy captures the real regtest address actually funded/signed.
        let spy = SpyCommitFunding::new("ignored");
        submit_commit_then_reveal(
            &mock_client,
            &ok_broadcasters(),
            "mock://asm-membership",
            MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            Network::Regtest,
            "action-match",
            fee_rate,
            &spy,
            ScriptBuf::new(),
            &cache,
            SendMode::Claim,
        )
        .await
        .expect("broadcast ok");

        let funded = spy.funded_commit_address().expect("commit was funded");
        let funded_addr = Address::from_str(&funded).unwrap().assume_checked();

        // The funded address is the real regtest (bcrt1) address; rendering it the way the
        // device would must reproduce the preview string exactly.
        assert_eq!(
            broadcast_tx::device_facing_commit_address(
                &funded_addr,
                Network::Regtest,
                Some(HwDeviceType::Trezor)
            ),
            preview_address,
            "preview and broadcast must derive the same commit address"
        );
        assert!(
            funded.starts_with("bcrt1p") && preview_address.starts_with("bc1p"),
            "sanity: funded is regtest, preview is the mainnet HRP a Trezor shows for coin 0'"
        );
    }

    async fn submit_through(
        client: &MockOrchestratorClientLargeAction,
        spy: &SpyCommitFunding,
        broadcaster: MockBroadcaster,
    ) -> Result<(String, String), BroadcastError> {
        let chain: Vec<std::sync::Arc<dyn crate::application::tx_broadcaster::TxBroadcaster>> =
            vec![std::sync::Arc::new(broadcaster)];
        submit_commit_then_reveal(
            client,
            &chain,
            "mock://asm-membership",
            strata_l1_txfmt::MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            bitcoin::Network::Regtest,
            "action-outcome",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await
    }

    /// What a failed bundle broadcast leaves behind, per commit outcome (#516).
    #[derive(Debug, PartialEq)]
    struct Aftermath {
        reported_failed: bool,
        released: bool,
        recorded_commit: bool,
    }

    /// #516: the commit's outcome drives the proposal. Only an explicit rejection releases the
    /// coins and reports `failed`.
    #[tokio::test]
    async fn failed_bundle_is_settled_by_the_commit_outcome() {
        use crate::application::tx_broadcaster::FailureKind;

        let kept = |recorded_commit| Aftermath {
            reported_failed: false,
            released: false,
            recorded_commit,
        };
        type ErrorCheck = fn(&BroadcastError) -> bool;
        let cases: Vec<(MockBroadcaster, ErrorCheck, Aftermath)> = vec![
            (
                MockBroadcaster::failing("node", "bad-txns-inputs-missingorspent"),
                |e| matches!(e, BroadcastError::BroadcastRejected { .. }),
                Aftermath {
                    reported_failed: true,
                    released: true,
                    recorded_commit: false,
                },
            ),
            (
                MockBroadcaster::unreachable("node"),
                |error| matches!(error, BroadcastError::AllBroadcastersFailed { .. }),
                kept(false),
            ),
            (
                MockBroadcaster::ambiguous("node"),
                |e| matches!(e, BroadcastError::BroadcastUncertain { .. }),
                kept(false),
            ),
            (
                MockBroadcaster::landing_commit_then(
                    "node",
                    FailureKind::Rejected,
                    "reveal rejected",
                ),
                |e| matches!(e, BroadcastError::RevealNotBroadcast { .. }),
                kept(true),
            ),
            (
                MockBroadcaster::landing_commit_then(
                    "node",
                    FailureKind::Ambiguous,
                    "connection dropped after sending the reveal",
                ),
                |error| matches!(error, BroadcastError::RevealNotBroadcast { .. }),
                kept(true),
            ),
        ];

        for (broadcaster, expected_error, expected) in cases {
            let spy = SpyCommitFunding::new("ignored");
            let client = MockOrchestratorClientLargeAction::new();

            let error = submit_through(&client, &spy, broadcaster)
                .await
                .unwrap_err();

            assert!(expected_error(&error), "got: {error:?}");
            let transactions = error.signed_transactions().unwrap();
            let commit: bitcoin::Transaction =
                bitcoin::consensus::encode::deserialize_hex(&transactions.commit_tx_hex).unwrap();
            let reveal: bitcoin::Transaction =
                bitcoin::consensus::encode::deserialize_hex(&transactions.reveal_tx_hex).unwrap();
            assert_eq!(commit.compute_txid(), spy.built_txid());
            assert_eq!(reveal.input[0].previous_output.txid, commit.compute_txid());
            let aftermath = Aftermath {
                reported_failed: client.reported_statuses().iter().any(|s| s == "failed"),
                released: spy.released() == vec![spy.built_txid()],
                recorded_commit: spy.recorded() == vec![spy.built_txid()],
            };
            assert_eq!(aftermath, expected, "{error:?}");
        }
    }

    #[tokio::test]
    async fn absent_commit_returns_its_coin_after_an_unclear_or_undelivered_broadcast() {
        use crate::application::commit_funding::{AdminWalletCommitFunding, PairPreview};
        use crate::application::psbt_signer::MnemonicPsbtSigner;
        use crate::application::tx_settle::{
            tests::StubLookup, AbsenceTracker, AbsenceWindow, Lookup, TxLookup,
        };
        use crate::application::wallet_service::WalletService;
        use crate::infrastructure::admin_wallet::load_admin_wallet;
        use bdk_wallet::chain::BlockId;
        use bdk_wallet::test_utils::{insert_checkpoint, receive_output_in_latest_block};
        use bitcoin::{hashes::Hash, key::UntweakedKeypair, Amount, BlockHash};
        use std::time::{Duration, Instant};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        const COIN: u64 = 100_000;
        let rate = FeeRate::new(1_000, 1_000).unwrap();
        let mut wallet = load_admin_wallet(MNEMONIC, Network::Regtest).unwrap();
        insert_checkpoint(
            &mut wallet,
            BlockId {
                height: 1_000,
                hash: BlockHash::all_zeros(),
            },
        );
        receive_output_in_latest_block(&mut wallet, Amount::from_sat(COIN));
        let service = Arc::new(WalletService::with_signer(
            wallet,
            Arc::new(MnemonicPsbtSigner::new()),
            Default::default(),
        ));
        let keypair = UntweakedKeypair::new(SECP256K1, &mut bitcoin::key::rand::thread_rng());
        let lookups: Vec<Arc<dyn TxLookup>> = vec![Arc::new(StubLookup::always(Lookup::NotFound))];
        let mut tracker = AbsenceTracker::new(AbsenceWindow::DEFAULT);

        for broadcaster in [
            MockBroadcaster::ambiguous("node"),
            MockBroadcaster::unreachable("node"),
        ] {
            let reveal = broadcast_tx::Reveal::new(
                &keypair,
                &[0x61; 128],
                Network::Regtest,
                &action_codec::encode_hex(&Action::Defcon1).unwrap(),
                MagicBytes::new(*b"ALPN"),
                service.preview_change_script().await,
            )
            .unwrap();
            let amount = reveal.commit_amount(rate).unwrap();
            let address = &reveal.commit_address;
            let fee = service
                .preview_commit_fee(address, amount, rate)
                .await
                .unwrap();
            let funding = AdminWalletCommitFunding {
                wallet_service: Arc::clone(&service),
                preview: PairPreview::new(address, amount, Some(fee), rate, Network::Regtest, None)
                    .unwrap(),
                device: None,
            };
            let (commit, _) = service
                .build_and_sign_tx(address.clone(), amount, rate, fee)
                .await
                .unwrap();
            let signed = reveal.sign(&keypair, &commit).unwrap();
            assert!(
                broadcast_bundle(&[Arc::new(broadcaster)], &funding, &commit, &signed)
                    .await
                    .is_err()
            );
            assert!(service.has_unsettled());
            assert_eq!(service.get_balance().await.unwrap().reserved_sats, COIN);
            let start = Instant::now();

            for seconds in [0, 300, 600] {
                service
                    .settle_unsettled(&lookups, &mut tracker, start + Duration::from_secs(seconds))
                    .await;
            }

            assert!(!service.has_unsettled());
            let balance = service.get_balance().await.unwrap();
            assert_eq!(balance.reserved_sats, 0);
            assert_eq!(balance.confirmed_sats, COIN);
        }
    }

    /// #516: the manual path has no orchestrator but the same rule — a rejected commit frees
    /// its coins.
    #[tokio::test]
    async fn manual_rejected_commit_releases_its_coins() {
        let spy = SpyCommitFunding::new("ignored");
        let chain: Vec<std::sync::Arc<dyn crate::application::tx_broadcaster::TxBroadcaster>> =
            vec![std::sync::Arc::new(MockBroadcaster::failing(
                "node",
                "bad-txns-inputs-missingorspent",
            ))];

        let result = broadcast_manual(
            &chain,
            "mock://asm-membership",
            strata_l1_txfmt::MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            bitcoin::Network::Regtest,
            &large_demo_action_hex(),
            1,
            "strata_admin",
            &[],
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
        )
        .await;

        assert!(
            matches!(result, Err(BroadcastError::BroadcastRejected { .. })),
            "got: {result:?}"
        );
        assert_eq!(spy.released(), vec![spy.built_txid()]);
    }

    async fn submit_with(
        client: &MockOrchestratorClientLargeAction,
        funding: &SpyCommitFunding,
        action_id: &str,
    ) -> Result<(String, String), BroadcastError> {
        submit_commit_then_reveal(
            client,
            &ok_broadcasters(),
            "mock://asm-membership",
            strata_l1_txfmt::MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            bitcoin::Network::Regtest,
            action_id,
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            funding,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await
    }

    /// #516: once the bundle is on the network, reporting `failed` would reopen the claim
    /// while the pair is live. Both transaction IDs are already registered.
    #[tokio::test]
    async fn reveal_report_failure_after_broadcast_never_fails_the_send() {
        let spy = SpyCommitFunding::new("ignored");
        let client =
            MockOrchestratorClientLargeAction::with_failing_report_of(&["reveal_broadcasted"]);

        let result = submit_with(&client, &spy, "action-report-down").await;

        let (commit_txid, reveal_txid) =
            result.expect("the bundle is on the network: the send succeeded");
        let mut expected = vec!["commit_broadcasted"];
        expected.extend(vec!["reveal_broadcasted"; REPORT_ATTEMPTS as usize]);
        assert_eq!(
            client.reported_statuses(),
            expected,
            "the reveal report is retried a bounded number of times and `failed` is never sent"
        );
        let registered = &client.reports()[0];
        assert_eq!(
            (
                registered.commit_txid.as_deref(),
                registered.reveal_txid.as_deref()
            ),
            (Some(commit_txid.as_str()), Some(reveal_txid.as_str())),
            "the orchestrator holds both txids from before the broadcast"
        );
        assert!(spy.released().is_empty(), "the commit is on the network");
        assert_eq!(
            spy.recorded()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            vec![commit_txid, reveal_txid],
            "both broadcast txs are recorded in the wallet so their coins stay spent"
        );
    }

    /// Broadcaster that only logs when it is called, next to the orchestrator's reports.
    struct ProbeBroadcaster {
        events: std::sync::Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl crate::application::tx_broadcaster::TxBroadcaster for ProbeBroadcaster {
        fn name(&self) -> &'static str {
            "probe"
        }
        async fn broadcast_pair(
            &self,
            _: &str,
            _: &str,
        ) -> Result<(), crate::application::tx_broadcaster::PairBroadcastError> {
            self.events.lock().unwrap().push("broadcast".to_string());
            Ok(())
        }
        async fn broadcast_one(
            &self,
            _: &str,
        ) -> Result<(), crate::application::tx_broadcaster::TxBroadcastError> {
            unimplemented!("pairs only")
        }
    }

    async fn submit_through_probe(
        client: &MockOrchestratorClientLargeAction,
        events: &std::sync::Arc<Mutex<Vec<String>>>,
        spy: &SpyCommitFunding,
    ) -> Result<(String, String), BroadcastError> {
        let probe: Vec<std::sync::Arc<dyn crate::application::tx_broadcaster::TxBroadcaster>> =
            vec![std::sync::Arc::new(ProbeBroadcaster {
                events: std::sync::Arc::clone(events),
            })];
        submit_commit_then_reveal(
            client,
            &probe,
            "mock://asm-membership",
            strata_l1_txfmt::MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            bitcoin::Network::Regtest,
            "action-pre-register",
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
            SendMode::Claim,
        )
        .await
    }

    /// #516: both txids reach the orchestrator before anything reaches the network, so a
    /// bundle whose later reports never land can still be reconciled from the orchestrator row.
    #[tokio::test]
    async fn both_txids_are_registered_before_any_broadcaster_is_called() {
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let client = MockOrchestratorClientLargeAction {
            events: Some(std::sync::Arc::clone(&events)),
            ..MockOrchestratorClientLargeAction::default()
        };
        let spy = SpyCommitFunding::new("ignored");

        submit_through_probe(&client, &events, &spy)
            .await
            .expect("submit ok");

        assert_eq!(
            events.lock().unwrap().clone(),
            vec![
                "report:commit_broadcasted",
                "broadcast",
                "report:reveal_broadcasted"
            ]
        );
        let registered = &client.reports()[0];
        assert!(registered.commit_txid.is_some() && registered.reveal_txid.is_some());
    }

    /// #516: if the orchestrator never takes the txids, nothing is broadcast — a bundle it
    /// cannot track would be unrecoverable. The coins are released,
    /// and `failed` reported (best effort) so the claim reopens.
    #[tokio::test]
    async fn pre_registration_failure_aborts_before_any_broadcast() {
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let client = MockOrchestratorClientLargeAction {
            events: Some(std::sync::Arc::clone(&events)),
            ..MockOrchestratorClientLargeAction::with_failing_reports()
        };
        let spy = SpyCommitFunding::new("ignored");

        let result = submit_through_probe(&client, &events, &spy).await;

        assert!(
            matches!(&result, Err(BroadcastError::RegistrationFailed { source, .. }) if matches!(source.as_ref(), BroadcastError::Orchestrator(_))),
            "{result:?}"
        );
        assert!(
            !events.lock().unwrap().iter().any(|e| e == "broadcast"),
            "nothing may be broadcast: {:?}",
            events.lock().unwrap()
        );
        let mut expected = vec!["commit_broadcasted"; REPORT_ATTEMPTS as usize];
        expected.push("failed");
        assert_eq!(client.reported_statuses(), expected);
        // The pre-registration may have landed with only its answer lost: `failed` names the
        // pair, so the orchestrator undoes it on a row that tracks it (#605).
        let reports = client.reports();
        let (registration, failed) = (&reports[0], reports.last().unwrap());
        assert!(failed.reveal_txid.is_some());
        assert_eq!(failed.commit_txid, registration.commit_txid);
        assert_eq!(failed.reveal_txid, registration.reveal_txid);
        assert_eq!(spy.released(), vec![spy.built_txid()]);
    }

    /// Before the broadcast nothing is on the network: a signer error still reports `failed`
    /// (so another signer can retry) and there is no commit to mark.
    #[tokio::test]
    async fn signer_error_before_broadcast_still_reports_failed() {
        let spy = SpyCommitFunding::rejecting();
        let client = MockOrchestratorClientLargeAction::new();

        let result = submit_with(&client, &spy, "action-signer-rejects").await;

        assert!(matches!(result, Err(BroadcastError::Setup(_))));
        assert_eq!(client.reported_statuses(), vec!["failed"]);
        assert!(spy.recorded().is_empty(), "nothing was broadcast");
    }

    /// A signed commit that fails before the broadcast (here: its reveal cannot be built)
    /// hands its inputs back and reports `failed`.
    #[tokio::test]
    async fn setup_error_after_the_commit_is_signed_releases_its_inputs() {
        let spy = SpyCommitFunding::paying_elsewhere();
        let client = MockOrchestratorClientLargeAction::new();

        let result = submit_with(&client, &spy, "action-reveal-fails").await;

        assert!(
            matches!(result, Err(BroadcastError::Setup(_))),
            "got: {result:?}"
        );
        assert_eq!(spy.released(), vec![spy.built_txid()]);
        assert!(spy.recorded().is_empty(), "nothing was broadcast");
        assert_eq!(client.reported_statuses(), vec!["failed"]);
    }

    /// Manual broadcast has no orchestrator, but the same reservation rule: a signed commit
    /// that never reaches the broadcast is released.
    #[tokio::test]
    async fn manual_setup_error_after_the_commit_is_signed_releases_its_inputs() {
        let spy = SpyCommitFunding::paying_elsewhere();

        let result = broadcast_manual(
            &ok_broadcasters(),
            "mock://asm-membership",
            strata_l1_txfmt::MagicBytes::new([0x62, 0x74, 0x00, 0x00]),
            bitcoin::Network::Regtest,
            &large_demo_action_hex(),
            1,
            "strata_admin",
            &[],
            crate::domain::fee_rate::FeeRate::from_raw_clamped(1_000),
            &spy,
            ScriptBuf::new(),
            &crate::infrastructure::admin_wallet::EnvelopeKeyCache::default(),
        )
        .await;

        assert!(
            matches!(result, Err(BroadcastError::Setup(_))),
            "got: {result:?}"
        );
        assert_eq!(spy.released(), vec![spy.built_txid()]);
        assert!(spy.recorded().is_empty(), "nothing was broadcast");
    }

    #[tokio::test]
    async fn reveal_confirmed_report_keeps_proposal_approved() {
        let mock = MockOrchestratorClient::new();
        super::report_broadcast(
            &mock,
            "action-1",
            "reveal_confirmed",
            None,
            Some("commit-txid"),
            Some("reveal-txid"),
            None,
        )
        .await
        .expect("report ok");

        let req = mock
            .last_report_request
            .lock()
            .unwrap()
            .clone()
            .expect("report captured");
        assert_eq!(req.broadcast_status, "reveal_confirmed");
        assert_eq!(req.proposal_status, None);
    }

    #[test]
    fn claim_conflict_message_hides_the_json_only_for_the_authority_gate() {
        let gate = r#"{"error":"conflict: a broadcast for this authority is already in flight","errorCode":"conflict"}"#;
        assert_eq!(
            super::claim_conflict_message(gate),
            "A broadcast for this authority is already in flight."
        );
        let other =
            r#"{"error":"conflict: proposal must be in 'approved' state","errorCode":"conflict"}"#;
        assert!(super::claim_conflict_message(other).contains("approved"));
        let limit = r#"{"error":"conflict: you already sent the most commit and reveal pairs allowed for this proposal","errorCode":"conflict"}"#;
        assert_eq!(
            super::claim_conflict_message(limit),
            "You already sent the most commit and reveal pairs allowed for this proposal."
        );
    }
}

//! Client-side proposal domain types — pure data, no framework dependencies.

use serde::{Deserialize, Serialize};

use crate::domain::authority::Authority;

/// Summary of a cancel proposal attached to a target proposal's detail response.
#[derive(Debug, Clone, Deserialize)]
pub struct CancelProposalSummary {
    pub action_id: String,
    pub status: String,
    pub signatures: Vec<ProposalSignature>,
    pub required_signatures: u16,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionalStatus {
    Enacted,
    Canceled,
    Superseded,
    Expired,
}

/// A proposal as seen by the desktop client.
#[derive(Debug, Clone, Deserialize)]
pub struct Proposal {
    pub provisional_status: Option<ProvisionalStatus>,
    pub action_id: String,
    pub seq_no: u64,
    pub authority: Authority,
    pub status: String,
    pub required_signatures: u16,
    pub action_hex: String,
    /// Human-written label from the proposal author. Coordination metadata: not signed, not part
    /// of `action_hex`. `None` for proposals created before the field existed.
    #[serde(default)]
    pub title: Option<String>,
    pub signatures: Vec<ProposalSignature>,
    pub broadcast_status: String,
    pub commit_txid: Option<String>,
    pub reveal_txid: Option<String>,
    pub broadcast_error: Option<String>,
    pub target_action_id: Option<String>,
    pub activation_height: Option<u64>,
    /// ASM queue UpdateId assigned when the reveal tx confirmed. Used to build CancelAction.
    pub update_id_in_queue: Option<u32>,
    pub cancel_proposal: Option<CancelProposalSummary>,
    /// Whether the backend considers this proposal's action cancelable (live confirmation depth).
    #[serde(default)]
    pub is_cancelable: bool,
    /// An empty `commit_broadcasted` claim past the backend's reclaim window. Decided on the
    /// server clock. `false` from a backend that predates the field, which keeps the row in flight.
    #[serde(default)]
    pub broadcast_claim_stale: bool,
    /// Unix epoch milliseconds when the proposal was created.
    pub created_at: i64,
    /// Unix epoch milliseconds of the last change. Lets a screen say how long a bundle has been
    /// sitting where it is.
    pub updated_at: i64,
    /// Unix epoch milliseconds when the proposal stops being signable, from the window the
    /// backend enforces (#551). `None` from a backend that predates the field: no countdown is
    /// better than one computed against a window we cannot know.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// Every commit + reveal pair registered for the proposal, oldest first (#605). `None` from a
    /// backend that predates the field: it cannot register another pair, so none is offered.
    #[serde(default)]
    pub broadcast_attempts: Option<Vec<BroadcastAttempt>>,
}

/// One commit + reveal pair sent for a proposal (#605). The ASM acts on whichever is mined first.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct BroadcastAttempt {
    /// The signer whose session registered the pair; `None` for pairs that predate #605.
    pub broadcaster_pubkey: Option<String>,
    pub commit_txid: String,
    pub reveal_txid: String,
    /// Unix epoch milliseconds.
    pub created_at: i64,
}

/// A signature attached to a proposal.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProposalSignature {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

/// A cryptographic signature produced by a signer, awaiting submission.
#[derive(Debug, Clone)]
pub struct Signature {
    pub signer_pubkey: String,
    pub signature_hex: String,
}

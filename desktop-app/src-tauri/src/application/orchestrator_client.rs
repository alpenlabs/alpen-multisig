//! Orchestrator client contract — trait + request/error types.
//!
//! Concrete HTTP implementation lives in `crate::infrastructure::orchestrator_client`.

use asm_admin_core::{bundle::BundleFile, wire::OutcomesResponse};
use serde::{Deserialize, Serialize};

/// Errors from orchestrator communication.
#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error("HTTP request failed: {0}")]
    Request(String),
    #[error("Orchestrator returned error {status}: {message}")]
    Backend { status: u16, message: String },
    #[error("Failed to deserialize response: {0}")]
    Deserialization(String),
}

#[derive(Debug, Serialize)]
pub struct StartOrchestratorAuthRequest {
    pub authority: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestratorAuthChallenge {
    pub challenge_id: String,
    pub challenge_hex: String,
    pub challenge_message: String,
    pub issued_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct CompleteOrchestratorAuthRequest {
    pub challenge_id: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
    pub signature_format: String,
}

/// Credential response returned by the orchestrator. This type stays inside the Rust process;
/// renderer-facing commands return `OrchestratorAuthSessionView` instead.
#[derive(Debug, Clone, Deserialize)]
pub struct OrchestratorAuthSession {
    pub token: String,
    pub authority: String,
    pub signer_pubkey: String,
    pub expires_at_unix_ms: u64,
}

/// Abstracts the orchestrator HTTP API.
#[async_trait::async_trait]
pub trait OrchestratorClient: Send + Sync {
    async fn auth_challenge(
        &self,
        request: StartOrchestratorAuthRequest,
    ) -> Result<OrchestratorAuthChallenge, OrchestratorError>;

    async fn auth_verify(
        &self,
        request: CompleteOrchestratorAuthRequest,
    ) -> Result<OrchestratorAuthSession, OrchestratorError>;

    async fn auth_logout(&self) -> Result<(), OrchestratorError>;

    async fn bundles(&self) -> Result<Vec<Box<serde_json::value::RawValue>>, OrchestratorError>;

    async fn upload(
        &self,
        file: &BundleFile,
    ) -> Result<Box<serde_json::value::RawValue>, OrchestratorError>;

    /// Empty if the coordinator is older and finds no outcomes.
    async fn outcomes(&self) -> Result<OutcomesResponse, OrchestratorError>;
}

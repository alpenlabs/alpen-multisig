use desktop_app::application::orchestrator_auth::{self, OrchestratorAuthSessionView};
use desktop_app::application::orchestrator_client::{
    CompleteOrchestratorAuthRequest, OrchestratorAuthChallenge,
};
use desktop_app::application::orchestrator_url::validate_orchestrator_base_url;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartOrchestratorAuthInput {
    pub base_url: String,
    pub authority: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompleteOrchestratorAuthInput {
    pub base_url: String,
    pub challenge_id: String,
    pub signer_pubkey: String,
    pub signature_hex: String,
    pub signature_format: String,
}

#[tauri::command]
pub async fn orchestrator_auth_start(
    input: StartOrchestratorAuthInput,
) -> Result<OrchestratorAuthChallenge, String> {
    validate_orchestrator_base_url(&input.base_url)?;
    orchestrator_auth::start_challenge(&input.base_url, &input.authority).await
}

#[tauri::command]
pub async fn orchestrator_auth_complete(
    input: CompleteOrchestratorAuthInput,
    app: tauri::State<'_, desktop_app::application::asm_admin::AsmAdminState>,
) -> Result<OrchestratorAuthSessionView, String> {
    validate_orchestrator_base_url(&input.base_url)?;
    let session = orchestrator_auth::complete_auth(
        &input.base_url,
        CompleteOrchestratorAuthRequest {
            challenge_id: input.challenge_id,
            signer_pubkey: input.signer_pubkey,
            signature_hex: input.signature_hex,
            signature_format: input.signature_format,
        },
    )
    .await?;
    let authority = desktop_app::domain::authority::Authority::from_wire(&session.authority)
        .map_err(|error| error.to_string())?;
    app.signed_in(authority).await;

    Ok(session)
}

#[tauri::command]
pub fn orchestrator_auth_get_session() -> Result<Option<OrchestratorAuthSessionView>, String> {
    orchestrator_auth::get_session()
}

#[tauri::command]
pub async fn orchestrator_auth_logout() -> Result<(), String> {
    orchestrator_auth::logout().await
}

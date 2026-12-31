pub(crate) mod database;
pub(crate) mod outcomes;
#[cfg(test)]
mod tests;

use std::time::SystemTime;

use asm_admin_core::{
    bundle::{check_incoming, BundleError},
    wire::{ListResponse, OutcomesResponse, UploadRequest, UploadResponse},
};
use axum::{
    extract::{rejection::StringRejection, State},
    http::{header::CONTENT_TYPE, HeaderMap, StatusCode},
    Json,
};

use crate::{
    error::{AppError, Result},
    handlers::auth_session::AuthenticatedSession,
    infrastructure::{asm_role_membership::authority_to_role, asm_rpc},
    state::AppState,
};

pub(crate) async fn list(
    session: AuthenticatedSession,
    State(state): State<AppState>,
) -> Result<Json<ListResponse>> {
    let role = authority_to_role(session.authority).map_err(|_| AppError::NotFound)?;

    Ok(Json(state.database.list(role).await?))
}

pub(crate) async fn outcomes(
    session: AuthenticatedSession,
    State(state): State<AppState>,
) -> Result<Json<OutcomesResponse>> {
    let role = authority_to_role(session.authority).map_err(|_| AppError::NotFound)?;

    Ok(Json(state.database.outcomes(role).await?))
}

pub(crate) async fn receive(
    session: AuthenticatedSession,
    State(state): State<AppState>,
    headers: HeaderMap,
    text: std::result::Result<String, StringRejection>,
) -> Result<Json<UploadResponse>> {
    let role = authority_to_role(session.authority).map_err(|_| AppError::NotFound)?;
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());

    if !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json")) {
        return Err(AppError::BadRequest("expected application/json".into()));
    }

    let text = text.map_err(|error| match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => AppError::PayloadTooLarge,
        _ => AppError::BadRequest(error.body_text()),
    })?;
    let file =
        UploadRequest::from_json(&text).map_err(|error| AppError::BadRequest(error.to_string()))?;
    let authorities = asm_rpc::fetch_authorities(&state.asm_rpc_url)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot read ASM signer lists");
            // No role has a signer list. The check still rejects malformed files
            // and identifies the required role before returning MissingSigners.
            Default::default()
        });
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(anyhow::Error::from)?
        .as_secs();
    let checked =
        check_incoming(file, state.network, now, &authorities).map_err(|error| match error {
            BundleError::MissingSigners(required) if required != role => AppError::NotFound,
            BundleError::MissingSigners(_) => AppError::Unavailable(error.to_string()),
            _ => AppError::BadRequest(error.to_string()),
        })?;

    if checked.bundle.role() != role {
        return Err(AppError::NotFound);
    }

    Ok(Json(state.database.save(&checked.bundle).await?))
}

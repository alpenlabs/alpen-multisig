use crate::{asm_admin, state::AppState};
use asm_admin_core::wire::{BUNDLES, OUTCOMES};
use axum::{
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

pub mod auth;
pub mod auth_session;

#[cfg(test)]
mod tests;

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn ready() -> Json<Value> {
    Json(json!({ "status": "ready" }))
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/ready", get(ready))
        .route("/api/v1/auth/challenge", post(auth::auth_challenge))
        .route("/api/v1/auth/verify", post(auth::auth_verify))
        .route("/api/v1/auth/logout", post(auth::auth_logout))
        .route(BUNDLES, get(asm_admin::list).post(asm_admin::receive))
        .route(OUTCOMES, get(asm_admin::outcomes))
        .with_state(state)
}

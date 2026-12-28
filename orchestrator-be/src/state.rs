use crate::asm_admin::database::Database;
use crate::domain::auth::{AuthSession, PendingAuthChallenge};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Clone)]
pub struct AppState {
    pub database: Database,
    pub asm_rpc_url: Arc<String>,
    pub challenges: Arc<RwLock<HashMap<String, PendingAuthChallenge>>>,
    pub sessions: Arc<RwLock<HashMap<String, AuthSession>>>,
    pub auth_challenge_ttl_ms: u64,
    pub auth_session_ttl_ms: u64,
    /// The chain the ASM is anchored to; names the network in the admin signing message.
    pub network: bitcoin::Network,
}

impl AppState {
    pub fn new(
        database: Database,
        asm_rpc_url: String,
        auth_challenge_ttl_ms: u64,
        auth_session_ttl_ms: u64,
        network: bitcoin::Network,
    ) -> Self {
        Self {
            database,
            asm_rpc_url: Arc::new(asm_rpc_url),
            challenges: Arc::new(RwLock::new(HashMap::new())),
            sessions: Arc::new(RwLock::new(HashMap::new())),
            auth_challenge_ttl_ms,
            auth_session_ttl_ms,
            network,
        }
    }
}

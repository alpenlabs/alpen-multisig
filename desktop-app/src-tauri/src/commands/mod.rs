//! Tauri IPC command boundary — thin wrappers that delegate to the application layer.

pub(crate) mod action_builder;
pub(crate) mod admin_id;
pub(crate) mod admin_id_certificate;
pub(crate) mod admin_wallet;
pub(crate) mod asm_state;
pub(crate) mod authentication;
pub(crate) mod fee_rates;
pub(crate) mod hw_wallet;
pub(crate) mod invoke;
pub(crate) mod node_config;
pub(crate) mod orchestrator_auth;
pub(crate) mod proposal_state;
pub(crate) mod proposals;
pub(crate) mod signing;
pub(crate) mod system;

pub(crate) mod payout_admin;

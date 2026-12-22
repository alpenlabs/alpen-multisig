//! Application layer — business logic for backend communication.
//!
//! `orchestrator_client` defines the HTTP client contract (trait + DTOs);
//! the implementation lives in `crate::infrastructure`.

pub mod asm_admin;
pub mod authentication;
pub mod commit_funding;
pub mod fee_estimation;
pub mod orchestrator_auth;
pub mod orchestrator_client;
pub mod orchestrator_url;
pub mod psbt_signer;
pub mod tx_broadcaster;
pub mod tx_settle;
pub mod wallet_send;
pub mod wallet_service;
pub mod wallet_session;
pub mod wallet_transactions;

pub mod payout_admin;

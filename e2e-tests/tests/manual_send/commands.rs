//! Compile the same command handlers as the desktop binary for headless checks.
#![allow(dead_code)]

#[path = "../../../desktop-app/src-tauri/src/commands/action_builder.rs"]
pub mod action_builder;
#[path = "../../../desktop-app/src-tauri/src/commands/asm_state.rs"]
mod asm_state;
#[path = "../../../desktop-app/src-tauri/src/commands/proposal_state.rs"]
pub mod proposal_state;
#[path = "../../../desktop-app/src-tauri/src/commands/proposals.rs"]
pub mod proposals;
#[path = "../../../desktop-app/src-tauri/src/commands/signing.rs"]
pub mod signing;

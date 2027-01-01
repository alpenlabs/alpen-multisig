//! Shared rules for the ASM admin roles. Callers supply the ASM state and clock.
pub mod action_bytes;
pub mod bundle;
pub mod state;
pub mod status;
mod visibility;
pub mod wire;

#[cfg(test)]
mod tests;

---
description: Rust backend API, auth, and coordination-layer conventions
paths:
  - "orchestrator-be/**/*.rs"
---

# Rust Backend Conventions

## Architecture Boundaries

- Limit ASM coordination to sign-in, storage, sync and outcomes of past bundles. Never compute another status, lock sends or record transaction IDs.
- Do not re-implement or override canonical protocol validity rules enforced by the ASM/SPS-65 logic
- Allow only hygiene checks server-side (malformed input, duplicate signatures, structural consistency)
- Keep handlers thin and place domain logic in dedicated modules/services
- Keep role/authority concerns isolated (Alpen Admin, Strata Admin, Sequencer Manager, Security Council, Payout Admin)

## API and Auth

- Build HTTP APIs with Axum patterns: typed extractors, shared app state, and explicit error-to-response mapping
- Require authentication for every read/write endpoint that touches multisig state
- Use nonce + expiry bounded sessions and bind each session to exactly one multisig authority
- Verify signer authorization against the canonical signer set derived from current onchain ASM state
- Ensure non-signers cannot infer pending proposal existence through status codes, timing, or payload differences

## ASM bundles

- If the action's role differs from the session role, then return 404.
- If an upload is valid, then accept it even for a repeated ID or sequence number.
- If uploads overlap, then read, merge and write under one lock so both sets of admitted signers and signed reveals survive.
- If an uploaded reveal fails to decode or its tag and first inscription script do not match the action and number, then omit it. Never count embedded signatures.
- Preserve the [ASM bundle invariants](../../docs/specs/asm-admin-local-database.md#invariants).

## Testing and Reliability

- Add unit tests for authority isolation, signature checks and concurrent merges
- Add integration tests for auth/session flows and multisig-scoped access control
- Prefer deterministic serialization/hash fixtures for protocol payload compatibility checks
- Keep observability structured (request IDs, authority scope, action IDs) without logging sensitive signing material

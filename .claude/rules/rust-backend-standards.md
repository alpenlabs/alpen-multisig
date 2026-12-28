---
description: Rust backend coding standards for Axum services and Tauri shell
paths:
  - "orchestrator-be/**/*.rs"
  - "desktop-app/src-tauri/**/*.rs"
  - "asm-admin-core/**/*.rs"
---

# Rust Backend Standards

- Use idiomatic Rust module boundaries (`mod`, `pub(crate)`) to keep internal APIs narrow
- Keep handlers thin and delegate domain logic to service/domain modules
- Model domain errors with typed enums and map them explicitly to HTTP responses
- Avoid panics in request paths; return typed errors (`Result<T, E>`) with contextual diagnostics
- Keep protocol-relevant identifiers strongly typed (`ActionId`, `SeqNo`, authority/role IDs)
- Use `u64` for sequence numbers and preserve deterministic hashing/serialization behavior
- Keep persistence access in repository/data-access layers and avoid SQL leakage into handlers
- Prefer `serde`-typed request/response models with explicit validation steps at boundaries
- Add unit tests for domain invariants and integration tests for Axum routes/auth flows
- Run `cargo clippy -- -D warnings` before considering work done (zero tolerance for warnings)

## ASM admin local database

[Invariants and enforcing functions](../../docs/specs/asm-admin-local-database.md#invariants)

1. If a bundle is imported or uploaded, then check the exact fields, type, version and receiver network.
2. If the network, number and action bytes match, then merge by signer and keep the later creation time.
3. If a signature is admitted, then it verifies for the message and key and the key is a current signer of the action's role.
4. If the app reports a status, then derive it locally from the bundle, one ASM state, the clock and this run's observations.
5. If the outcome is Enacted, Canceled or Superseded, then observe the transition at most one block apart or see the update leave early.
6. If the app exports a bundle, then include exactly the bundle fields.
7. If data comes from the coordinator, then store only independently checked and merged bundles.
8. If the app holds a bundle for the signed-in role and network, then queue it for upload until covered or finally refused.
9. If uploads overlap, then keep the admitted signers of both under one lock.
10. If an upload is valid for the session, then accept it regardless of order.
11. If the app builds a pair, then use the rate and each signed virtual size for fees and omit the commit's replace signal.
12. If the app restarts, then no bundle, send or status survives.
13. If delivery of a signed pair fails or is uncertain, then keep the error and both raw transactions with the bundle until exit and show them only in the sending app.

## Payout admin local database

Preserve these invariants when changing block payouts bundles, verification or sync.
The spec is [Payout admin local database](../../docs/specs/payout-admin-local-database.md#invariants);
the checks live in `payout-admin-core/src/bundle.rs`, `payout-admin-core/src/past.rs` and `payout-admin-core/src/verification.rs`, shared by the app and the coordinator.

- If a PSBT exists in a local database or on the coordinator, then its unsigned transaction never changes; only signatures are added (`Bundle::merge`, `Bundle::merge_psbt`). Claims are removed only in the "Block payouts" dialog, before the PSBT exists.
- If a PSBT is accepted into a local database or by the coordinator, then the amount and script of every input equal the spent output on Bitcoin (`check_inputs`, called by `check_incoming` and `Bundle::create`).
- If a PSBT is shown as verified, then this app has checked, since it started, false-claim reports that cover every claim input of the PSBT (`VerifiedClaims::is_verified`).
- If the app asks the Ledger to sign a PSBT, then the PSBT is verified.
- If "verified" is set, then this app set it; it is never read from a bundle file or from the coordinator (`VerifiedClaims` has no `Deserialize`).
- If a transaction is in Past, then it is confirmed on Bitcoin (`place`).
- If a PSBT is in a bundle that has not expired, its transaction is outside the Past list and unconfirmed on Bitcoin, and none of its inputs is spent in another confirmed transaction, then the PSBT is shown in Pending, also after a reorganization (`place`, `Bundle::classify`, `bundle_ended`).
- If an input of a transaction is spent in another confirmed transaction, then the transaction is removed from the screens (`place`).
- If an update is valid, then the coordinator accepts it (`check_incoming` once per upload, then `Bundle::merge` into the stored copy).
- If a transaction is in a Past list, then it stays there, counts as final for every bundle that holds it, and is never shown as pending (`PastTransaction::final_facts`).
- If a bundle is deleted, then it ended by the deletion rule (every PSBT 6 deep or spent elsewhere 6 deep, or expired with no PSBT at 1 to 5 confirmations; `bundle_ended`), and exactly its 6-deep transactions that no staying bundle holds move to Past, with the facts of the same refresh (`past::end_bundles`). Each party deletes by its own clock and Electrum server.
- If the coordinator deletes a bundle, then its creation timestamp is the one the cleanup pass classified (`Database::end`).
- If two uploads of the same bundle arrive at the same time, then the stored bundle holds the signatures of both (`Database::save`).
- If the app has signed in to a coordinator since it started and a bundle is in its upload queue, then the app does not delete the bundle (`LocalDatabase::may_delete`). A bundle leaves the queue only on an acknowledgment or a refusal as invalid (`is_refusal`); a sign-in only adds to the queue.
- If a transaction is in a party's Past list, then the party never asks Electrum about it again. Each refresh or cleanup pass checks every other held transaction once (`past::confirmation_checks`).
- If data comes from the coordinator, then the app stores it only after its own check passed, merged into its own bundles or its own Past list. The app stores nothing else about that data (`LocalDatabase::receive`, `LocalDatabase::take_past`).

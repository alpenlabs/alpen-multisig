# ADR-009: ASM `v0.6.2`

**Status:** Accepted
**Date:** 2027-01-01
**Extends:** [ADR-001](./001-alpen-crate-dependencies.md) and supersedes the pin chosen in
[ADR-008](./008-asm-pin-v0.5-signer-address.md).

## Decision

Pin these tags:

- `alpenlabs/asm` `v0.6.2` (before: `v0.5.0-rc.1`), also for the `asm/` submodule
- `alpenlabs/strata-common` `v0.6.0`, `alpenlabs/ssz-gen` `v0.19.0` and `alpenlabs/bitcoin-bosd` `v0.14.0`,
  as in the ASM workspace
- `alpenlabs/strata-bridge` `v0.4.0-rc.3`, which uses the same ASM tag

The ASM is pinned by tag and no longer by commit. Cargo treats a tag and its commit as two sources, so the old
pin compiled the ASM crates twice: once for the app and once for the bridge.

## What changes

- **Cancels** — On chain, a cancel carries only the queue ID of its target. The signing message no longer has the
  line `Target Id`. The signatures do not cover the ID. If two identical updates are queued, then the same
  signatures can cancel either of them.
- **Safe Harbor address updates** — The signing message shows the address and no longer the descriptor hex. The
  app shows only the address too.
- **Verification key updates** — The ASM ignores an update if its key does not parse. The app and the coordinator
  refuse such an update before anyone signs.
- **Params file** — The chain's start moved into `genesis`. `runtime` holds the values of later spec versions.
  `safe_harbor_address` is an address.

## Bundle format

The bundle format and the bundle IDs stay the same. The ASM library no longer encodes a whole action, so
[`action_bytes.rs`](../../../asm-admin-core/src/action_bytes.rs) does. A test compares every action type with
bytes written by the `v0.5.0` library.

## Consequences

- Signatures on cancels and Safe Harbor address updates made with `v0.5` do not verify. All other signatures do.
  Do not import an old file of a Safe Harbor address update. The app drops the signatures, but keeps a stored send
  that the ASM ignores.
- On its first start, the new coordinator deletes all stored ASM bundles. This update keeps
  block payouts data.
- Update the app, the coordinator and the ASM node together. A `v0.5` app cannot cancel on a `v0.6` ASM.
- Reset the local stack with `./scripts/local-stack.sh --clean`, because the params file changed.

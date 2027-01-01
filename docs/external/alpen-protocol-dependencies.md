> **Outdated** — ASM workspace dependencies, coordinator codec and proposal storage. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Alpen Protocol Dependencies and Upgrades

Strata Multisig does not implement the governance protocol itself. It uses Alpen's own Rust crates for the
admin transaction types, their SSZ encoding, the signing message and threshold verification. This document lists
which crates are used, where their versions are set, and how to move to a new ASM release.

The decision history is in [ADR-001](../architecture/adrs/001-alpen-crate-dependencies.md) and
[ADR-009](../architecture/adrs/009-asm-pin-v0.6.md).

## Current versions

| Source | Version | Pinned as |
|---|---|---|
| [`alpenlabs/asm`](https://github.com/alpenlabs/asm) | `v0.6.2` | `tag` |
| [`alpenlabs/strata-common`](https://github.com/alpenlabs/strata-common) | `v0.6.0` | `tag`. The same version the pinned ASM uses |
| [`alpenlabs/ssz-gen`](https://github.com/alpenlabs/ssz-gen) (`ssz`) | `v0.19.0` | `tag` |
| [`alpenlabs/bitcoin-bosd`](https://github.com/alpenlabs/bitcoin-bosd) | `v0.14.0` | `tag`. Must come from the same source as the ASM's, or the Safe Harbor types do not match |
| [`alpenlabs/strata-bridge`](https://github.com/alpenlabs/strata-bridge) | `v0.4.0-rc.3` | `tag`. For the connector and bridge transaction types used by `payout-admin-core` |
| Rust toolchain | `nightly-2026-07-01` | `rust-toolchain.toml` |
| `asm/` git submodule | `v0.6.2` | Used to build the ASM runner for the local stack |

None of the Alpen crates are on crates.io, so all are git dependencies. All are pinned by tag. The bridge names the ASM and `strata-common` by tag too. With the same tags, the app and the bridge share one copy of each crate. `Cargo.lock` records the exact commits.

The whole workspace builds on nightly Rust, because `ssz` needs nightly features. When the Alpen crates build on stable, the workspace can move back to stable.

## Where versions are set

The Cargo workspace has five members: `orchestrator-be`, `desktop-app/src-tauri`, `e2e-tests`,
`regtest-dev-api` and `payout-admin-core`. `regtest-dev-api` does not use Alpen crates.

| File | What it pins |
|---|---|
| Root `Cargo.toml`, `[workspace.dependencies]` | Every Alpen crate the backend and the desktop app use, plus `ssz`, `bitcoin`, `secp256k1` and `bitcoin-bosd` |
| `e2e-tests/Cargo.toml` | Some crates come from the root, but **these are pinned again here**: `strata-asm-manifest-types`, `strata-asm-spec`, `strata-asm-proto-admin`, `strata-asm-proto-checkpoint`, `strata-asm-worker`, `strata-btc-verification`, `strata-test-utils-arb`, `strata-test-utils-btcio` (ASM), and `strata-predicate`, `strata-btc-types`, `strata-identifiers`, `strata-l1-envelope-fmt`, `strata-merkle`, `strata-tasks` (strata-common) |
| `desktop-app/src-tauri/Cargo.toml` | Desktop tests pin `strata-asm-spec` inline. |
| `payout-admin-core/Cargo.toml`, `e2e-tests/Cargo.toml` | Both use the Alpen `musig2` fork on `fix/deserialization-mismatch`. `Cargo.lock` records the resolved commit. |
| `.gitmodules` / `asm/` | The ASM source the local stack's runner is built from |
| `rust-toolchain.toml` | The nightly toolchain |

Update the workspace pins and the matching inline dependency declarations together.

## Crates used

### From `alpenlabs/asm`

Some crates were renamed upstream. The root `Cargo.toml` keeps the old names with `package =`.

| Crate (name in this repo) | Upstream package | Purpose | Used by |
|---|---|---|---|
| `strata-asm-txs-admin` | `strata-asm-proto-admin-txs` | Admin transaction types and the signing message | backend, desktop, e2e |
| `strata-asm-proto-administration` | `strata-asm-proto-admin` | Admin subprotocol state: queued updates and sequence numbers | backend, desktop, e2e |
| `strata-asm-admin-threshold-sig` | — | Threshold config; signers as P2WPKH addresses | backend, desktop, e2e |
| `strata-asm-admin-types` | — | Shared admin types | backend, desktop, e2e |
| `strata-asm-params` | — | `Role`, admin init config | backend, desktop, e2e |
| `strata-asm-common` | — | Subprotocol trait and shared types | backend, desktop, e2e |
| `strata-asm-proto-checkpoint` | — | Checkpoint state (sequencer key, OL STF) | backend, desktop, e2e |
| `strata-asm-proto-bridge`, `strata-asm-bridge-types` | — | Bridge state, Safe Harbor address | backend, desktop, e2e |
| `strata-asm-txs-test-utils` | `strata-asm-proto-txs-test-utils` | Test helpers | e2e |
| `strata-asm-worker`, `strata-asm-spec`, `strata-asm-manifest-types`, `strata-btc-verification`, `strata-test-utils-*` | — | Running the ASM in protocol tests | e2e |

### From `alpenlabs/strata-common`

| Crate | Purpose | Used by |
|---|---|---|
| `strata-crypto` | Signature primitives | backend, desktop, e2e |
| `strata-identifiers` | Shared identifiers | desktop, e2e |
| `strata-predicate` | Predicate keys for VK updates | backend, desktop, e2e |
| `strata-l1-txfmt` | SPS-50 header (magic bytes, tags) | backend, desktop, e2e |
| `strata-l1-envelope-fmt` | SPS-51 envelope of the reveal | backend, desktop, e2e |
| `strata-btc-types` | Bitcoin types | e2e |

The regtest tests that launch a node also need **Bitcoin Core 30.2** (`bitcoind` on `PATH`). Without it they are skipped.

## Where the app touches the crates

The governance backend and desktop each keep their action codec in `infrastructure/action_codec.rs`
([backend](../../orchestrator-be/src/infrastructure/action_codec.rs),
[desktop](../../desktop-app/src-tauri/src/infrastructure/action_codec.rs)). When an upstream release renames or
reshapes `MultisigAction`, `Role` or the threshold config, check these codecs and their callers.

The ASM encodes updates, but not a whole action. [`action_bytes.rs`](../../asm-admin-core/src/action_bytes.rs)
encodes the action in a bundle. Its test checks every action type against bytes written with the ASM `v0.5.0` library.

## Upgrading to a new ASM release

1. **Pick the versions.** Choose the new `alpenlabs/asm` tag. Then read the `strata-common`, `ssz` and
   `bitcoin-bosd` versions from that tag's own `Cargo.toml`. They must match it, or the same type will exist
   twice and fail to compile.
2. **Update every pin:**
   - the root `Cargo.toml` (`tag`);
   - the matching inline pins in `e2e-tests/Cargo.toml` and `desktop-app/src-tauri/Cargo.toml`;
   - the `asm/` submodule (`git -C asm checkout <tag>`).
   If the ASM's toolchain changed, update `rust-toolchain.toml` too.
3. **Build and test:** `cargo build`, then `cargo test --workspace`. Fix compile errors in the two
   `action_codec.rs` files first. `every_action_keeps_its_v0_5_bytes` must pass. If it cannot, then the bundle version must change.
4. **Check the signing message.** Compare `SigningMessage::for_action` in the new release with
   [Verifying What You Sign](./verifying-what-you-sign.md) and update the doc. If the message changed, signatures
   made under the old version no longer verify.
5. **Reset state if the wire format changed.** Old proposals can fail to decode or acquire a different meaning. Add a coordinator migration that
   removes them, and reset the local stack with `./scripts/local-stack.sh --clean`.
6. **Release together.** Ship a new orchestrator and a new desktop build at the same time. A desktop on one ASM
   version and an orchestrator on another will not agree on proposals.
7. **Record it.** Update the version table above. For a wire-format change, write an ADR, as was done for
   ADR-009.

## Risks

- **Release candidate.** The bridge tag `v0.4.0-rc.3` is not a final release.
- **Pre-1.0 upstream.** Alpen crates change their APIs between releases; the move from Borsh to SSZ is one example.
  Treat each upgrade as a code change, not a routine bump.
- **Repeated pins.** Inline test dependencies can drift from the root pins. If they do, the tests
  run against a different ASM from the one the app ships with.
- **Nightly Rust.** A toolchain update can break the build. The pinned nightly avoids surprises, but the pin has to
  be moved on purpose.
- **Clean builds are slow.** Git dependencies are cloned in full. CI caching helps.

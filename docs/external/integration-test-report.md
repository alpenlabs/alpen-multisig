> **Outdated** — Coverage of the proposal API and status tests. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Integration Test Report

**Satisfies: Proposal §Deliverables** — Automated integration test suite

## Overview

Strata Multisig is tested at four levels:

- **Rust unit tests** in the backend, desktop shell and `payout-admin-core`.
- **Protocol integration tests** that run the real Alpen/Strata crates against a regtest Bitcoin node and the ASM.
- **Frontend unit tests.**
- **WebDriver end-to-end specs** that drive the real Tauri binary against the local Docker stack.

The first three levels run in CI for code changes targeting `main` or `develop`. WebDriver runs on demand.

This report reflects the code at v0.5.0-rc.1. Counts are test functions in the source; run the commands under [Running tests locally](#running-tests-locally) to get current results.

## Test Environment

| Component | Configuration |
|-----------|---------------|
| **Language** | Rust (nightly, pinned in `rust-toolchain.toml`), TypeScript |
| **Test frameworks** | `cargo test`; Node scripts for frontend unit tests; WebdriverIO + `tauri-driver` for end-to-end |
| **Protocol crates** | `strata-asm-*` from `alpenlabs/asm` at `v0.5.0-rc.1`, see [Alpen Protocol Dependencies](./alpen-protocol-dependencies.md) |
| **Network** | Local regtest (`bitcoind`); no public testnet |
| **Hardware wallets** | Not used in CI. Manual QA specs (`*.qa.js`) run against the Trezor emulator, Ledger Speculos, or physical devices; see [Hardware Wallet Compatibility Matrix](./hardware-wallet-matrix.md) |

## Test Inventory

| Suite | Location | Tests | Runs in CI |
|-------|----------|-------|------------|
| Backend unit + route tests | `orchestrator-be` | 227 (9 `#[ignore]`) | Yes |
| Backend Postgres / regtest integration | `orchestrator-be` (the ignored `postgres_*` / `regtest_*` tests) | 9 | Yes, as a separate step |
| Desktop shell unit tests | `desktop-app/src-tauri` | 555 (3 `#[ignore]`) | Yes |
| Admin Block Payout core | `payout-admin-core` | 53 | Yes |
| Integration tests | `e2e-tests/tests` | 24 in 13 files | Yes, except the ignored Admin Block Payout Docker regtest test |
| Frontend unit and contract tests | `desktop-app/src/**/*.test.ts(x)` | 102 files | Yes (`npm run test:unit`) |
| WebDriver end-to-end | `desktop-app/e2e-webdriver/test/specs/*.e2e.js` | 12 specs | Manual dispatch runs 6 |
| WebDriver manual QA (hardware / emulator) | `desktop-app/e2e-webdriver/test/specs/*.qa.js` | 7 specs | No, run by hand |

### Protocol integration (`e2e-tests`)

The governance tests build real `MultisigAction` payloads, sign them, embed them in commit/reveal transactions (SPS-50 header + SPS-51 envelope) and check the ASM's verdict:

| File | What it covers |
|------|----------------|
| `e2e_admin_subprotocol.rs`, `e2e_admin_commit_reveal.rs` | Encoding, signing and commit/reveal construction for admin actions |
| `e2e_propose_sign.rs`, `e2e_proposal_lifecycle.rs` | Proposal creation, signature collection and lifecycle |
| `e2e_signer_update_enacted_light.rs` | Strata Admin signer update through enactment |
| `e2e_vk_update_enacted.rs` | Strata Admin verification key update through enactment |
| `e2e_enactment_predicate.rs` | The enactment check the orchestrator uses |
| `e2e_cancel_proposal.rs` | Cancel of a queued update |
| `e2e_defcon_probe.rs` | Defcon 1 and Defcon 3, including a Defcon 3 canceled inside its window |
| `e2e_council_rotation.rs` | Security Council signer update |
| `e2e_safe_harbor_address.rs` | Safe Harbor address update |
| `payout_admin_regtest_seed.rs` | ASM history decoding and an opt-in regtest with Electrum, software signers and the coordinator using memory and Postgres |
| `e2e_harness_hello_world.rs` | Harness smoke test |

### WebDriver end-to-end (`*.e2e.js`)

Driven against the real Tauri binary and the local Docker stack, signing with test mnemonics:

- **Login and wallet:** wallet connection and login (`wallet-smoke`), Admin Wallet panel, fee bump.
- **Proposal flow:** create a signer update, co-sign to quorum, send the commit/reveal pair.
- **Defcon 1 creation.**
- **Admin ID:** verification certificate and the single source of the Admin ID.
- **Signing and wallet UI:** clipboard copy, that no passphrase field exists, that the raw sighash is never shown.

The manual `*.qa.js` specs cover hardware wallets: Ledger and Trezor login, Admin ID certificate, passphrase wallet choice and refusal, and Trezor Safe 7 pairing.

## Update Type Coverage

| Update type | Authority | Protocol integration (`e2e-tests`) | Notes |
|-------------|-----------|------------------------------------|-------|
| Signer update | Strata Admin | **Yes**, through enactment | Also WebDriver |
| Verification key update (`OlStfVk`) | Strata Admin | **Yes**, through enactment | |
| Security Council signer update | Strata Admin | **Yes** | |
| Safe Harbor address update | Strata Admin | **Yes** | |
| Operator update | Strata Admin | No | Covered by unit/codec tests only |
| Signer update | Sequencer Manager | No | Covered by unit/codec tests only |
| Sequencer update | Sequencer Manager | No | Covered by unit/codec tests only |
| Signer update | Alpen Admin | No | Covered by unit/codec tests only |
| Verification key update (`EeStfVk`) | Alpen Admin | No | Encoding and enactment detection are implemented; no end-to-end test |
| Cancel | Any authority with queued updates | **Yes** | |
| Defcon 1 | Security Council | **Yes** | Also WebDriver (creation) |
| Defcon 3 and its cancel | Security Council | **Yes** | |
| Block payouts transaction | Admin Block Payout | Yes, separate Bitcoin flow | Opt-in Docker regtest plus core and coordinator tests |

"Unit/codec tests only" means the action is built, encoded and decoded in the desktop and backend unit tests, but no test runs it against the ASM through enactment. Those unit tests were not audited case by case.

### Multisig Role Coverage

| Authority | Coverage | Notes |
|-----------|----------|-------|
| **Strata Administrator** | Most update types end to end | Operator update by unit tests only |
| **Security Council** | Full | Defcon 1 and Defcon 3 against a regtest ASM |
| **Strata Sequencer Manager** | Unit tests only | No end-to-end test of its immediate-execution path |
| **Alpen Administrator** | Unit tests only | Both update types are implemented; neither has an end-to-end test |
| **Admin Block Payout** | Core, coordinator and regtest | Software test keys in the regtest. Ledger steps are in the [tester guide](../payout-admin/guide.md). |

## Test Execution

### Running Tests Locally

```bash
# All Rust tests
cargo test --workspace

# Backend only
cargo test -p orchestrator-be

# Backend Postgres / regtest integration (needs Postgres and bitcoind, as in CI)
cargo test -p orchestrator-be -- --ignored postgres_ regtest_

# Desktop shell only
cargo test -p desktop-app

# Protocol integration tests
cargo test -p alpen-multisig-e2e-tests

# A single test
cargo test -p orchestrator-be -- test_name

# Frontend unit tests
npm run test:unit --workspace desktop-app

# WebDriver end-to-end (Linux, local Docker stack); see scripts/README.md
./scripts/run-e2e.sh --clean --stop-after
```

### CI Pipeline

`.github/workflows/ci.yml` detects changed paths on pull requests and pushes to `develop` and `main`. Rust and frontend jobs run for paths covered by the code filter:

- **Rust:** `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace` (including `e2e-tests` against a regtest `bitcoind`), the orchestrator's Postgres/regtest integration tests, and a release-profile check.
- **Frontend:** `npm audit`, Prettier, ESLint, unit and contract tests, and the production build.

`.github/workflows/e2e.yml` runs the WebDriver suite. It is started by hand (`workflow_dispatch`), not on push or pull request, because a full run takes about 40–55 minutes.

`.github/workflows/release.yml` runs `cargo audit` and `cargo deny` before building a release.

### Test Data

Tests use deterministic test vectors:

- Signer keys derived from fixed test seeds.
- Pre-computed SSZ encodings of action payloads.
- Expected signing messages checked against the ASM crates.
- Fixed ASM parameters for the regtest chain.

## Known Limitations

1. **No hardware wallets in CI.** Hardware flows are covered by manual QA specs and manual testing.
2. **WebDriver is not automatic.** Regressions in the full desktop flow are caught only when the suite is run by hand.
3. **Regtest only.** There is no public testnet run.
4. **Uneven end-to-end coverage.** Sequencer Manager and Alpen Admin actions have no end-to-end test (see [Update Type Coverage](#update-type-coverage)).

## Related Documents

- [Architecture Overview](./architecture-overview.md) — System design and component boundaries
- [API Reference](./api-reference.md) — Backend API
- [Research Assessment](./research-assessment.md) — Protocol integration details
- [`scripts/README.md`](../../scripts/README.md) — Running the WebDriver suite locally

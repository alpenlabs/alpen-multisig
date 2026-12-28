> **Outdated** — ASM access, send tracking, recovery and fee bumps for commits. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Strata Multisig — Handoff

**Audience:** the Alpen engineers taking ownership of Strata Multisig.
**As of:** 2026-12-07, release **v0.5.0-rc.1**.

## 1. Purpose and current state

Strata Multisig is handed over at release **v0.5.0-rc.1**. It lets authorized signers propose, approve and broadcast governance actions for the Strata bridge and the Alpen rollup (SPS-50, SPS-51, SPS-65).

- **Delivered:** a Tauri desktop app (React + Rust) and an Axum coordination backend (`orchestrator-be`).
- **Repo:** `alpenlabs/alpen-multisig`. Releases are built from version tags.

## 2. Scope and limitations

> Outdated: since the payout admin local database, the coordinator no longer combines signatures into a broadcast; it stores block payouts bundles and the Past list, and the desktop app broadcasts. See [the payout admin local database spec](../specs/payout-admin-local-database.md).

The full governance proposal lifecycle is covered for four authorities: Alpen Admin, Strata Admin, Sequencer Manager and Security Council. Admin Block Payout is a separate Bitcoin flow. Signers verify a false-claim report and use Ledger to sign a block payouts transaction. The coordinator loads `signers.toml`, combines signatures and broadcasts the completed transaction through Electrum. See the [Admin Block Payout guide](../payout-admin/guide.md).

**Covered**

- Ledger and Trezor connection, and role-checked sign-in by signature.
- Create, sign and send governance proposals for all four authorities, including Defcon 1/3 and Safe Harbor. Queued updates can also be canceled.
- Admin Wallet: receive (QR code, address rotation), send, fee bump (RBF/CPFP) and commit funding.
- Manual fallback when the backend is down.
- Reproducible release builds and optional PGP signatures over checksums (see [§6](#6-build-release-and-signing) for what is not yet signed).

**Limitations**

- **Admin Block Payout:** Ledger signing is implemented. Trezor cannot sign block payouts transactions.
- **Soft/Hard bridge updates:** never defined upstream, so they were retired.
- **Environment:** there is no official testnet. Everything was validated on regtest only.
- **Devices:**
  - Trezor One (no Taproot) is not supported.
  - Ledger Nano S support is limited, and Ledger Blue is untested.
  - Other HWI devices (BitBox02, Coldcard, Jade) are not integrated.

## 3. System overview and repo map

> Outdated: since the payout admin local database, the backend no longer broadcasts for Admin Block Payout; the desktop app does. See [the payout admin local database spec](../specs/payout-admin-local-database.md).

Signing happens on each signer's desktop, with keys on a hardware wallet. For governance, the backend verifies and collects signatures and tracks the commit/reveal pair. For Admin Block Payout, it also broadcasts. Bitcoin Core, the ASM runner and Electrum already exist and are not part of this delivery.

![System overview: signer desktops sign and broadcast; the backend only coordinates](./assets/system-overview.svg)

This diagram does not show Admin Block Payout.

Diagram source: [`assets/system-overview.excalidraw`](./assets/system-overview.excalidraw).

| Path | What it is |
|------|------------|
| `orchestrator-be/` | The Axum backend, split into `domain/`, `application/`, `infrastructure/` and `handlers/`. It stores data in Postgres when `DATABASE_URL` is set and in memory otherwise. |
| `desktop-app/src/` | The React 18 + TypeScript frontend: screens, hooks, wallet, and `api/tauri-bridge.ts` |
| `desktop-app/src-tauri/` | The Tauri 2 Rust shell: signing, hardware wallet adapters and the backend client |
| `payout-admin-core/` | Deployment and signer roster, false-claim report verification, transaction construction and signature handling |
| `e2e-tests/` | Integration tests against the Alpen/Strata protocol crates |
| `regtest-dev-api/` | Regtest faucet and mining helper used by the local stack |
| `desktop-app/e2e-webdriver/` | WebDriver tests that run against the real Tauri binary |
| `release-keys/`, `scripts/` | Public release keys, local-stack scripts and reproducible-build verification |

The workspace pins Alpen/Strata git dependencies in the root `Cargo.toml`. The test manifests and `payout-admin-core` also have inline git dependencies. See [Alpen Protocol Dependencies and Upgrades](./alpen-protocol-dependencies.md).

## 4. Getting started

A new engineer can run the full stack on a local regtest network by following the [Local Dev Smoke Test Guide](./local-dev-smoke-test-guide.md). It ends with a proposal created, signed by two signers and broadcast.

| Task | Command |
|------|---------|
| Start the local stack (Bitcoin regtest, Electrum, ASM, Postgres, orchestrator, faucet on port 3001) | `./scripts/local-stack.sh` |
| Build the Rust workspace | `cargo build` |
| Run all tests | `cargo test --workspace` |
| Run the backend only (port 3000) | `BITCOIN_RPC_USER=user BITCOIN_RPC_PASS=password cargo run -p orchestrator-be` |
| Run the desktop app | `cd desktop-app && npm install && npm run tauri dev` |
| WebDriver smoke test | `cd desktop-app/e2e-webdriver && npm run test:e2e` |

Unless `ORCHESTRATOR_PROFILE=production`, the backend uses in-memory storage when `DATABASE_URL` is absent.

### Testing with hardware wallet emulators

The full signing flow can be tested without a physical device, using the Trezor emulator or Ledger's Speculos against the local stack. Load the emulator with one of the local test seeds so the device signs as a registered signer. Signer 1 is `multiply toss magic exclude crawl obey garden black apart room village neglect`, and the full list is in the smoke test guide's Quick reference. These seeds are for regtest only.

1. Start the local stack: `./scripts/local-stack.sh`.
2. Start one of the emulators below.
3. Run the app with `cd desktop-app && npm run tauri dev`. Connect the hardware wallet on the connect screen, then create, sign and send a proposal as in the smoke test.

**Trezor emulator.** Needs a local clone of [`trezor-firmware`](https://github.com/trezor/trezor-firmware), plus `trezord-go`, `uv` and `python3` in `PATH`.

- Create `scripts/config.json` (gitignored) with `trezor_repo`, `mnemonic` and, optionally, `trezor_model`. The default model is `T2B1` (Safe 3).
- Start: `./scripts/trezor-up.sh --build` the first time, then `./scripts/trezor-up.sh`. The PIN is `1234`.
- Stop: `./scripts/trezor-down.sh`.
- The app finds the emulator through the `trezord-go` bridge, so no `.env` change is needed.

**Ledger emulator (Speculos).** Needs Docker and the Bitcoin **testnet** app ELF from [app-bitcoin-new releases](https://github.com/LedgerHQ/app-bitcoin-new/releases), e.g. `bitcoin_testnet_nanosp.elf`.

- Start: `./scripts/ledger-up.sh <path/to/bitcoin_testnet_nanosp.elf> --seed "<test seed>"`. Add `--model nanos` or `--model nanox` for other devices. It serves on `http://localhost:5001`.
- In `desktop-app/.env`, set `LEDGER_SPECULOS_URL=http://localhost:5001`, then restart the app.
- Signing is auto-approved by default. Set `LEDGER_SPECULOS_AUTO_APPROVE=0` to approve on the Speculos web UI yourself. You then see the real "Confirm on your device" prompt and its 180 s timeout.
- For a physical Ledger, leave `LEDGER_SPECULOS_URL` unset and open the **Bitcoin Test** app (≥ 2.1.0) on the device.

All script options are in [`scripts/README.md`](../../scripts/README.md).

## 5. Deployment and operations

Only the orchestrator and its Postgres database need deploying. Each signer installs the desktop app themselves. Full steps and every environment variable are in the [Backend Deployment Guide](./backend-deployment-guide.md).

| Component | Deploy? | Notes |
|-----------|---------|-------|
| Orchestrator (`target/release/server`) | Yes | Port 3000, routes under `/api/v1`. **Single instance only**, because sign-in sessions live in memory and a restart signs everyone out. TLS, CORS restrictions and rate limiting go in a reverse proxy. |
| PostgreSQL 15+ | Yes | Holds pending proposals and signatures, so back it up. Migrations run at startup, so the database user needs DDL rights. |
| Bitcoin Core (mainnet) | No, reuse the existing node | Read-only RPC. It must run with `-txindex=1`, and the orchestrator refuses to start if the node reports that the index is missing. |
| ASM runner | No, already deployed | The orchestrator only needs its URL, in `STRATA_ADMIN_STATE_RPC_URL`. |
| Desktop app | No, installed per signer | Signers set the ASM, Bitcoin RPC and Electrum endpoints in the **Node connection** dialog, opened from the network indicator in the header. The Orchestrator URL is configurable in every node mode. Changing it requires signing in again. |

**Operational rules**

- **The ASM must be the real, deployed runner.** The orchestrator checks governance membership at sign-in and before storing a signature. It also reads thresholds, sequence numbers, enactment state and the Admin Block Payout deployment. If its RPC is unreachable, signers cannot sign in and proposals never reach Enacted. `mock://` ASM URLs require a test build or the `dev-mocks` feature.
- **Orchestrator and ASM versions must match.** The code is pinned to ASM `v0.5.0-rc.1`. Some ASM upgrades change the admin wire format. After one of those, the orchestrator needs a rebuild and its stored proposals a reset. Old payloads can fail to decode, change meaning, or carry signatures that no longer verify. See [Resetting state after an ASM pin bump](../operations/asm-pin-bump-reset.md).
- **Set `ORCHESTRATOR_PROFILE=production` and `BITCOIN_NETWORK=bitcoin`.**
  - Without the production profile, a missing `DATABASE_URL` silently falls back to memory, and proposals are lost on restart.
  - The network defaults to `regtest`.
- **Health checks:** `GET /api/v1/health` reports the process is up. `GET /api/v1/ready` reports the Bitcoin RPC is reachable.
- **Common incidents:**
  - **A proposal is stuck in broadcast.** An empty claim older than 10 minutes can be reclaimed. A stale claim with txids is released when the indexed node finds every pair abandoned or foreign.
  - **Sign-in fails.** Check current governance membership, the challenge signature and the 2-minute challenge lifetime.
  - **Cross-authority access fails.** Sessions are authority-scoped: proposal detail reads return `404`, writes and the additional-broadcast pre-check return `401`.
- **Mainnet desktop release.** After the backend is live, a desktop release with mainnet defaults is planned. It needs the final public URLs of the orchestrator, ASM RPC, Bitcoin RPC and Electrum, plus the mainnet magic bytes from Alpen.

## 6. Build, release and signing

Pushing a `v*` tag runs `.github/workflows/release.yml`. It checks the version, runs `cargo audit` and `cargo deny`, builds every platform and publishes a GitHub Release. Platform signing and real release keys are not set up yet. The macOS release can trigger a Gatekeeper warning. The repository publishes only a test PGP key.

| Area | State at v0.5.0-rc.1 | Reference |
|------|-----------------|-----------|
| Artifacts | `.deb`, `.rpm` and `.AppImage` (Linux x86_64 and ARM), `.dmg` (macOS on Apple Silicon) | [Build and Release Process](./build-and-release-process.md) |
| PGP release signing | CI signs `SHA256SUMS` with the `PGP_PRIVATE_KEY` / `PGP_PASSPHRASE` secrets and the `PGP_SIGNER_ID` variable. It skips signing with a warning if `PGP_PRIVATE_KEY` is unset. Only `release-keys/test-signer.asc`, a test key, is committed. | [Release Signing](./release-signing.md), [`release-keys/README.md`](../../release-keys/README.md) |
| Multi-signer (M-of-N) | File naming supports one `SHA256SUMS.<signer>.asc` per signer, but CI produces one signature. Further signers attach theirs by hand. | [`release-keys/README.md`](../../release-keys/README.md) |
| Reproducible builds | The Linux and macOS desktop binaries and the `dist/` frontend are bit-for-bit reproducible. Installer wrappers and the `.dmg` are outside the reproducibility check. | [Reproducible Builds](./reproducible-builds.md), `scripts/verify-reproducible-build.sh` |
| macOS signing | Ad-hoc only and not notarized. Needs an Apple Developer ID from Alpen. | [Platform code signing requirements](../operations/platform-code-signing-requirements.md) |

To add a real release signer, the signer generates a key and commits `release-keys/<signer>.asc` through a PR. Then the CI secrets are set to that key.

## 7. Security posture

Private keys stay on the hardware wallet on mainnet, and the backend cannot forge or bypass signatures: the ASM verifies governance signatures when processing the reveal. Only an internal review has been done, so an independent audit before production is still recommended.

**What a new owner must keep true**

- **Mnemonic signing is dev-only.** The software signer is rejected on mainnet, and its IPC is off in release builds unless `ALLOW_DEV_MNEMONIC_SIGNING` is set.
- **The backend stays coordination-only.** It must never re-implement SPS-65 validity rules. It checks each new governance signature against the SPS-65 message and current authority membership. For mined reveals it also uses the ASM's verifier.
- **Sessions are authority-scoped.** A token for one authority cannot read or write another authority's proposals.

**Known issues**

- **Removed signers retain some access until session expiry.** A governance token remains usable for reads and coordination calls until expiry (24 hours by default). A removed signer's own signature fails the current-membership check. Approve can relay a valid signature from another current member.

**Not built in.** The orchestrator has no rate limiting and no audit log, and CORS allows any origin. Handle these at the reverse proxy until they are implemented.

## 8. Access and ownership to transfer

These items need an owner on the receiving side. Owners and dates are still to be agreed.

- [ ] CI secrets `PGP_PRIVATE_KEY` and `PGP_PASSPHRASE`, and the variable `PGP_SIGNER_ID`: set them to an Alpen employee's release key.
- [ ] Public release keys in `release-keys/`: replace `test-signer.asc` with real signer keys.
- [ ] Apple Developer ID for signing and notarization: provisioned by Alpen.
- [ ] Production orchestrator, Postgres and backups: hosted by Alpen infra on its own Postgres, wherever it usually deploys. The early-PoC staging stack on EC2 (`staging/`) is no longer in use, and nothing migrates from it.
- [ ] Final public URLs (orchestrator, ASM RPC, Bitcoin RPC, Electrum) and the mainnet magic bytes, needed for the mainnet-default desktop release.
- [ ] Alpen crate pins in the root `Cargo.toml`: an owner for future upgrades.

## 9. Useful links

| Document | What it covers |
|----------|----------------|
| [Architecture Overview](./architecture-overview.md) | How the desktop app, orchestrator, ASM and Bitcoin interact |
| [API Reference](./api-reference.md) | Orchestrator endpoints under `/api/v1` |
| [Proposal lifecycle states](./proposal-lifecycle-states.md) | What each proposal and broadcast status means |
| [Backend Deployment Guide](./backend-deployment-guide.md) | Deploying the orchestrator and its environment variables |
| [Runbook](../operations/runbook.md) | Day-to-day operation and common incidents |
| [ASM pin bump reset](../operations/asm-pin-bump-reset.md) | What to do when the ASM version changes |
| [Alpen Protocol Dependencies and Upgrades](./alpen-protocol-dependencies.md) | Alpen crates, version pins and upgrading the ASM |
| [Local Dev Smoke Test Guide](./local-dev-smoke-test-guide.md) | Running the full local stack, end to end |
| [Hardware Wallet Matrix](./hardware-wallet-matrix.md) | Supported devices and their limits |
| [Verifying What You Sign](./verifying-what-you-sign.md) | What signers check on the device before signing |
| [Build and Release Process](./build-and-release-process.md) | The release pipeline and its artifacts |
| [Verifying a Release](./verifying-releases.md) | How signers check a downloaded release |

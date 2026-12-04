# Strata Multisig — Handoff

**Audience:** the Alpen engineers taking ownership of Strata Multisig.
**As of:** 2026-12-04, release **v0.4.1**.

## 1. Purpose and current state

Strata Multisig is handed over at release **v0.4.1**, tagged on 2026-10-29 on `main`. It lets authorized signers propose, approve and broadcast governance actions for the Strata bridge and the Alpen rollup (SPS-50, SPS-51, SPS-65).

- **Delivered:** a Tauri desktop app (React + Rust) and an Axum coordination backend (`orchestrator-be`).
- **Release history:** 12 tagged releases, from v0.2.0 (2026-06-16) to v0.4.1.
- **Repo:** `wakeuplabs-io/alpen-multisig`. Work lands on `develop` through PRs, and releases merge `develop` into `main`.

## 2. Scope and limitations

The full governance proposal lifecycle is covered for four authorities: Alpen Admin, Strata Admin, Sequencer Manager and Security Council. The fifth, Payout Admin (`block_payout`), ships as a UI mock with sample data only.

**Covered**

- Ledger and Trezor connection, and role-checked sign-in by signature.
- Proposals for all four authorities, including Defcon 1/3 and Safe Harbor: create, sign, cancel, and broadcast as a commit/reveal pair.
- Admin Wallet: receive (QR code, address rotation), send, fee bump (RBF/CPFP) and commit funding.
- Manual fallback when the backend is down.
- Reproducible release builds and PGP-signed checksums (see [§6](#6-build-release-and-signing) for what is not yet signed).

**Limitations**

- **`block_payout`:**
  - No stock Ledger or Trezor can sign the bridge's AdminBurn taproot script.
- **Soft/Hard bridge updates:** never defined upstream, so they were retired.
- **Environment:** there is no official testnet. Everything was validated on regtest only.
- **Devices:**
  - Trezor One (no Taproot) is not supported.
  - Ledger Nano S support is limited, and Ledger Blue is untested.
  - Other HWI devices (BitBox02, Coldcard, Jade) are not integrated.

## 3. System overview and repo map

Signing happens on each signer's desktop, with keys on a hardware wallet. The backend only stores proposals and collects signatures. Bitcoin Core, the ASM runner and Electrum already exist and are not part of this delivery.

![System overview: signer desktops sign and broadcast; the backend only coordinates](./assets/system-overview.svg)

Diagram source: [`assets/system-overview.excalidraw`](./assets/system-overview.excalidraw).

| Path | What it is |
|------|------------|
| `orchestrator-be/` | The Axum backend, split into `domain/`, `application/`, `infrastructure/` and `handlers/`. It stores data in Postgres when `DATABASE_URL` is set and in memory otherwise. |
| `desktop-app/src/` | The React 18 + TypeScript frontend: screens, hooks, wallet, and `api/tauri-bridge.ts` |
| `desktop-app/src-tauri/` | The Tauri 2 Rust shell: signing, hardware wallet adapters and the backend client |
| `e2e-tests/` | Integration tests against the Alpen/Strata protocol crates |
| `regtest-dev-api/` | Regtest faucet and mining helper used by the local stack |
| `desktop-app/e2e-webdriver/` | WebDriver tests that run against the real Tauri binary |
| `release-keys/`, `scripts/` | Public release keys, local-stack scripts and reproducible-build verification |

Alpen/Strata crates are not on crates.io. They are git dependencies pinned in the root `Cargo.toml` under `[workspace.dependencies]`; [Alpen Protocol Dependencies and Upgrades](./alpen-protocol-dependencies.md) gives the upgrade procedure. Exception: `e2e-tests/Cargo.toml` still pins its own git dependencies inline.

## 4. Getting started

A new engineer can run the full stack on a local regtest network by following the [Local Dev Smoke Test Guide](./local-dev-smoke-test-guide.md). It ends with a proposal created, signed by two signers and broadcast.

| Task | Command |
|------|---------|
| Start the local stack (Bitcoin regtest, Electrum, ASM, Postgres, orchestrator, faucet on port 3001) | `./scripts/local-stack.sh` |
| Build the Rust workspace | `cargo build` |
| Run all tests | `cargo test --workspace` |
| Run the backend only (port 3000) | `cargo run -p orchestrator-be` |
| Run the desktop app | `cd desktop-app && npm install && npm run tauri dev` |
| WebDriver smoke test | `cd desktop-app/e2e-webdriver && npm run test:e2e` |

Without `DATABASE_URL` the backend uses in-memory storage, which is fine for local work.

### Testing with hardware wallet emulators

The full signing flow can be tested without a physical device, using the Trezor emulator or Ledger's Speculos against the local stack. Load the emulator with one of the local test seeds so the device signs as a registered signer. Signer 1 is `multiply toss magic exclude crawl obey garden black apart room village neglect`, and the full list is in the smoke test guide's Quick reference. These seeds are for regtest only.

1. Start the local stack: `./scripts/local-stack.sh`.
2. Start one of the emulators below.
3. Run the app with `cd desktop-app && npm run tauri dev`. Connect the hardware wallet on the connect screen, then create, sign and send a proposal as in the smoke test.

**Trezor emulator.** Needs a local clone of [`trezor-firmware`](https://github.com/trezor/trezor-firmware), plus `trezord-go`, `uv` and `python3` in `PATH`.

- Create `scripts/config.json` (gitignored) with `trezor_repo`, `mnemonic` and, optionally, `trezor_model`. The default model is `T2B1` (Safe 3).
- Start: `./scripts/trezor-up.sh --build` the first time, then `./scripts/trezor-up.sh`. The PIN is `1234`.
- Stop: `./scripts/trezor-down.sh`. Logs: `/tmp/trezord-go.log`, `/tmp/trezor-emu.log`.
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
| Bitcoin Core (mainnet) | No, reuse the existing node | Read-only RPC. It must run with `-txindex=1`, or the orchestrator cannot tell which broadcast was mined. |
| ASM runner | No, already deployed | The orchestrator only needs its URL, in `STRATA_ADMIN_STATE_RPC_URL`. |
| Desktop app | No, installed per signer | Signers set the ASM, Bitcoin RPC and Electrum endpoints in the **Node connection** dialog, opened from the network indicator in the header. The orchestrator URL is fixed at build time, except in Local node mode. |

**Operational rules**

- **The ASM must be the real, deployed runner.** The orchestrator uses it for four things: sign-in (signer-set membership), signature thresholds, sequence numbers and detecting enactment. If its RPC is unreachable, signers cannot sign in and proposals never reach Enacted. `mock://` ASM URLs are dev-only, and release builds refuse to start with one.
- **Orchestrator and ASM versions must match.** The code is pinned to ASM `v0.5.0-rc.1`. Some ASM upgrades change the admin wire format. After one of those, the orchestrator needs a rebuild and its stored proposals a reset. Otherwise old proposals decode wrongly, and nothing reports an error. See [Resetting state after an ASM pin bump](../operations/asm-pin-bump-reset.md).
- **Set `ORCHESTRATOR_PROFILE=production` and `BITCOIN_NETWORK=bitcoin`.**
  - Without the production profile, a missing `DATABASE_URL` silently falls back to memory, and proposals are lost on restart.
  - The network defaults to `regtest`.
- **Health checks:** `GET /api/v1/health` reports the process is up. `GET /api/v1/ready` reports the Bitcoin RPC is reachable.
- **Common incidents:**
  - **A proposal is stuck in broadcast.** A claim older than 10 minutes with no commit can be re-claimed by another signer.
  - **Sign-in fails.** Either the signer is not in the ASM signer set, or the 2-minute challenge expired.
  - **Cross-authority access fails.** Sessions are authority-scoped: reads return `404`, writes return `401`.
- **Mainnet desktop release.** After the backend is live, a desktop release with mainnet defaults is planned. It needs the final public URLs of the orchestrator, ASM RPC, Bitcoin RPC and Electrum, plus the mainnet magic bytes from Alpen.

## 6. Build, release and signing

Pushing a `v*` tag runs `.github/workflows/release.yml`. It checks the version, runs `cargo audit` and `cargo deny`, builds every platform and publishes a GitHub Release. Platform signing and real release keys are not set up yet. Current releases therefore install with OS warnings, and no Alpen employee key is in the trust set.

| Area | State at v0.4.1 | Reference |
|------|-----------------|-----------|
| Artifacts | `.deb`, `.rpm` and `.AppImage` (Linux x86_64), `.dmg` (macOS Apple Silicon only), and a portable `.exe` (Windows, cross-compiled on Linux, no installer) | [Build and Release Process](./build-and-release-process.md) |
| PGP release signing | CI signs `SHA256SUMS` with the `PGP_PRIVATE_KEY` / `PGP_PASSPHRASE` secrets and the `PGP_SIGNER_ID` variable. It skips signing with a warning if they are unset. Only `release-keys/test-signer.asc`, a test key, is committed. | [Release Signing](./release-signing.md), [`release-keys/README.md`](../../release-keys/README.md) |
| Multi-signer (M-of-N) | File naming supports one `SHA256SUMS.<signer>.asc` per signer, but CI produces one signature. Further signers attach theirs by hand. | [`release-keys/README.md`](../../release-keys/README.md) |
| Reproducible builds | The Linux and macOS desktop binaries and the `dist/` frontend are bit-for-bit reproducible. Installers, the `.dmg` and the Windows binary are not. | [Reproducible Builds](./reproducible-builds.md), `scripts/verify-reproducible-build.sh` |
| macOS signing | Ad-hoc only and not notarized. Needs an Apple Developer ID from Alpen. | [Platform code signing requirements](../operations/platform-code-signing-requirements.md) |
| Windows signing | None. Needs an Authenticode certificate from Alpen. | same |

To add a real release signer, the signer generates a key and commits `release-keys/<signer>.asc` through a PR. Then the CI secrets are set to that key.

## 7. Security posture

Private keys stay on the hardware wallet on mainnet, and the backend cannot forge or bypass signatures: the ASM verifies them at enactment. Only an internal review has been done, so an independent audit before production is still recommended.

**What a new owner must keep true**

- **Mnemonic signing is dev-only.** The software signer is rejected on mainnet, and its IPC is off in release builds unless `ALLOW_DEV_MNEMONIC_SIGNING` is set.
- **The backend stays coordination-only.** It must never re-implement SPS-65 validity rules. When it checks signatures on mined reveals, it calls the ASM's own verifier.
- **Sessions are authority-scoped.** A token for one authority cannot read or write another authority's proposals.

**Known issues**

- **Removed signers keep access for up to 24 hours.** A session token lasts 24 hours, and membership is checked only at sign-in. A signer removed from the multisig during that window can still use the backend.
- **Approvals are not bound to the session's signer.** `POST /proposals/:action_id/approve` stores the `signer_pubkey` from the request body without comparing it to the session ([`handlers/proposals.rs`](../../orchestrator-be/src/handlers/proposals.rs)). A signer can therefore add an approval under another signer's key. Create and cancel do perform this check.

Neither issue can change on-chain state, because the ASM rejects invalid signatures at enactment. Both can, however, make the backend show misleading coordination state.

**Not built in.** The orchestrator has no rate limiting and no audit log, and CORS allows any origin. Handle these at the reverse proxy until they are implemented.

## 8. Access and ownership to transfer

These items need an owner on the receiving side. Owners and dates are still to be agreed.

- [ ] CI secrets `PGP_PRIVATE_KEY` and `PGP_PASSPHRASE`, and the variable `PGP_SIGNER_ID`: set them to an Alpen employee's release key.
- [ ] Public release keys in `release-keys/`: replace `test-signer.asc` with real signer keys.
- [ ] Apple Developer ID and Windows Authenticode certificate: provisioned by Alpen.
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

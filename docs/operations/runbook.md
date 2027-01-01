# Backend operations runbook (P-051)

**Back up the database before updating. The update deletes all old ASM proposals, their signatures and
their send records, including transaction IDs. This applies to finished, canceled and expired proposals too.**
The update to ASM `v0.6` also deletes all ASM bundles, because their signatures may no longer verify. Admins
create the open proposals again. Update the app, the coordinator and the ASM node together.
The coordinator updates Postgres automatically on startup. It keeps block payouts data in the current
format but deletes the older block payouts records stored by `v0.5.0-rc.1`. An older coordinator
cannot run on the updated database. To roll back, restore the backup.

If a previous build of PR #37 created the database with migration `20261222000000`, the coordinator
refuses to start. Recreate that database. Use one Postgres database per network.

The coordinator signs admins in and stores and syncs [ASM bundles](../specs/asm-admin-local-database.md).
The app checks each bundle and computes its status locally. The coordinator has no ASM send records.

## Health

| Endpoint | Meaning |
|----------|---------|
| `GET /api/v1/health` | Process up |
| `GET /api/v1/ready` | HTTP handler responds. No dependency checks. |

## Environment

| Variable | Required | Notes |
|----------|----------|-------|
| `ORCHESTRATOR_PROFILE=production` | Prod | Makes `DATABASE_URL` mandatory; without it a missing database silently falls back to memory |
| `DATABASE_URL` | Prod | Postgres for durable bundles |
| `STRATA_ADMIN_STATE_RPC_URL` | Yes | ASM runner JSON-RPC. Default `http://127.0.0.1:8080`. `mock://` URLs require a test build or the `dev-mocks` feature. |
| `BITCOIN_NETWORK` | Yes | `bitcoin` on mainnet. Default `regtest`. Part of the governance signing message. Signatures made for another network fail verification. |
| `SERVER_HOST` | Prod | Default `127.0.0.1` (local only); set `0.0.0.0` behind a proxy |
| `SERVER_PORT` | No | Default `3000` |
| `AUTH_CHALLENGE_TTL_MS` | No | Sign-in challenge lifetime; default `120000` (2 min) |
| `AUTH_SESSION_TTL_MS` | No | Bearer session lifetime from sign-in; default `86400000` (24 h) |
| `RUST_LOG` | No | Log level, e.g. `info` |

The coordinator ignores `BITCOIN_RPC_URL`, `BITCOIN_RPC_USER`, `BITCOIN_RPC_PASS` and `PROPOSAL_EXPIRY_DAYS`.
The desktop handles Bitcoin broadcast and the seven-day expiry.

## Desktop signing and broadcast

The desktop takes its broadcast defaults from **`desktop-app/.env`** (see `desktop-app/.env.example`). At startup the app loads the nearest `.env`: the first one found in its working directory or a parent folder. `npm run tauri dev` starts in `desktop-app/src-tauri`, so a `desktop-app/src-tauri/.env` would win over `desktop-app/.env`. No env flag gates broadcast. Signing capability is decided per signer by network (`allowed_on`):

- Mnemonic signing works on regtest, testnet, testnet4 and signet. It never works on mainnet.
- Hardware wallets work on any network.

The mnemonic-signing IPC is dev/E2E-only. Debug builds expose it automatically; release builds expose it only with `ALLOW_DEV_MNEMONIC_SIGNING` (P-040, see `docs/specs/secret-custody-wave2.md`).

The wallet panel and commit funding use the connected wallet:

- **Hardware wallets** open a watch-only session (`wallet_session_init_watch_only`), and the device signs.
- **The mnemonic session** (`wallet_session_init`) uses the same dev-signing gate.
- **The commit/reveal envelope key** is a fresh random keypair for each broadcast. It is never derived from a seed and never persisted.

`ADMIN_WALLET_REGTEST_MNEMONIC` is removed; do not set it.

## Incidents

### Failed or uncertain ASM send

**Save the bundle after sending offline or if the coordinator did not confirm the reveal.**
Anyone with the bundle can broadcast the reveal, even after expiry. Sending again can cost another set of fees.

1. Reconnect the original Admin Wallet with the same passphrase.
2. Load the latest bundle from the coordinator or a saved file before making other payments.
3. Check Electrum connectivity if the app cannot determine delivery.
4. Check the latest transaction results on the bundle. While Approved, the app retries missing transactions every 30 seconds.
5. If the commit was refused or is gone, coordinate a new send with the other admins.
6. If the commit is present and the reveal is waiting or missing, review **Raise fee** on the bundle.
7. Confirm the replacement child on the device. A missing reveal travels with the child through Bitcoin Core.

If the node refused the commit or package, then **Send manually** shows all three signed transactions.
Check the node's reason before retrying. If the reveal fails for its fee, then submit the reveal and
fee transaction together with `submitpackage` after the node accepts the commit.
If approval lapses, then the app stops retries and raises. A stuck child's funds remain tied up until mining or eviction.

### Access

- **Auth failures.** Confirm the signer is in the ASM signer set for the selected authority. Confirm the challenge was signed within `AUTH_CHALLENGE_TTL_MS`.
- **Cross-authority access.** A session lists only its role's bundles. Uploading another role's bundle returns 404.
- **Everyone signed out.** Sessions live in memory, so a coordinator restart ends them all. Signers sign in again.

## Logs

Logs go to stdout at the level set by `RUST_LOG`. Check the sending desktop for broadcast errors.

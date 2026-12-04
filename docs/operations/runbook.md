# Backend operations runbook (P-051)

Deployment steps and every variable in detail: [Backend Deployment Guide](../external/backend-deployment-guide.md).

## Health

| Endpoint | Meaning |
|----------|---------|
| `GET /api/v1/health` | Process up |
| `GET /api/v1/ready` | Bitcoin RPC reachable (the orchestrator does not broadcast). Does not check the ASM. |

## Environment

| Variable | Required | Notes |
|----------|----------|-------|
| `ORCHESTRATOR_PROFILE=production` | Prod | Makes `DATABASE_URL` mandatory; without it a missing database silently falls back to memory |
| `DATABASE_URL` | Prod | Postgres for durable proposals |
| `STRATA_ADMIN_STATE_RPC_URL` | Yes | ASM runner JSON-RPC. Default `http://127.0.0.1:8080`. `mock://` URLs are refused outside dev builds. |
| `BITCOIN_NETWORK` | Yes | `bitcoin` on mainnet. Default `regtest`. Part of the signed message: a wrong value fails every signature check. |
| `BITCOIN_RPC_URL`, `BITCOIN_RPC_USER`, `BITCOIN_RPC_PASS` | Yes | `/ready`, activation heights, and deciding which commit + reveal pair was mined. Defaults point at local regtest. The node **must run with `-txindex=1`**: without it the orchestrator cannot tell which of several pairs was mined first, and takes the tracked pair's `reveal_confirmed` report unchecked (#605). The orchestrator logs an error at startup when the index is missing, and a warning while it is still syncing. |
| `SERVER_HOST` | Prod | Default `127.0.0.1` (local only); set `0.0.0.0` behind a proxy |
| `SERVER_PORT` | No | Default `3000` |
| `PROPOSAL_EXPIRY_DAYS` | No | Days a `pending` proposal stays open; default `7` |
| `AUTH_CHALLENGE_TTL_MS` | No | Sign-in challenge lifetime; default `120000` (2 min) |
| `AUTH_SESSION_TTL_MS` | No | Bearer session lifetime from sign-in; default `86400000` (24 h, #582) |
| `BITCOIN_RPC_*` | Yes | Used for readiness, activation heights and broadcast reconciliation. The orchestrator refuses to start if the node reports a missing transaction index. Start Bitcoin Core with `-txindex=1`. A syncing index or an unreachable node logs a warning and startup continues. |
| `RUST_LOG` | No | Log level, e.g. `info` |

## Desktop signing and broadcast

Broadcast configuration lives in **`desktop-app/.env`** only (see `desktop-app/.env.example`; loaded at Tauri startup from a fixed path, not the working directory). No env flag gates broadcast. Signing capability is decided per signer by network (`allowed_on`):

- Mnemonic signing works on regtest, testnet, testnet4 and signet. It never works on mainnet.
- Hardware wallets work on any network.

The mnemonic-signing IPC is dev/E2E-only. Debug builds expose it automatically; release builds expose it only with `ALLOW_DEV_MNEMONIC_SIGNING` (P-040, see `docs/specs/secret-custody-wave2.md`).

The wallet panel and commit funding follow the login session:

- **Hardware wallets** open a watch-only session (`wallet_session_init_watch_only`), and the device signs.
- **The mnemonic session** (`wallet_session_init`) is dev-only and not registered in production builds.
- **The commit/reveal envelope key** is a fresh random keypair for each broadcast. It is never derived from a seed and never persisted.

`ADMIN_WALLET_REGTEST_MNEMONIC` is removed; do not set it.

## Incidents

1. **Proposal stuck in broadcast.** Check the desktop logs and the proposal's `broadcast_status`, `commit_txid`, `reveal_txid` and `broadcast_attempts`. There is no admin reset endpoint; recovery is built in:
   - **Claimed but never sent.** The proposal is `commit_broadcasted` with no txids, and the claim is older than 10 minutes. It shows `broadcast_claim_stale: true` and any signer can claim and send it again.
   - **Sent but not confirming,** e.g. low fee. Another signer can send their own commit/reveal pair, up to 3 per signer. The ASM acts on whichever reveal is mined first.
2. **Auth failures.** Confirm the signer is in the ASM signer set for the selected authority. Confirm the challenge was signed within `AUTH_CHALLENGE_TTL_MS`.
3. **Cross-authority access.** Sessions are authority-scoped (P-002). Reading another authority's proposal returns `404`; writing to it returns `401`.
4. **Everyone signed out.** Sessions live in memory, so a restart of the orchestrator ends them all. Signers sign in again.

## Logs

Logs go to stdout, at the level set by `RUST_LOG`. Every proposal handler is instrumented with `tracing`, and its spans carry the `authority` and `action_id`. There is no request ID yet. Correlate by `action_id` and time.

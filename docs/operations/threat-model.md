# Threat model (P-051) — summary

**SSOT (security — assets & risks):** Pair with [`specs/signer-safety-model.md`](../specs/signer-safety-model.md) for signer UX principles. This doc covers threats and mitigations; signer-safety covers what the signer must verify. Read both; do not duplicate.

## Assets

- Signer Admin ID keys (hardware wallet; software mnemonic on regtest/testnet/signet only)
- Admin Wallet keys that pay broadcast fees (hardware wallet, BIP-86)
- Per-broadcast envelope key (random, in memory only, never persisted)
- Session bearer tokens (authority-scoped, in orchestrator memory)
- ASM bundles with signed actions (app memory, coordinator storage and unencrypted exports)

## Trust boundaries

For [ASM bundles](../specs/asm-admin-local-database.md), the app trusts its ASM node for signer lists and state.
The coordinator is untrusted. It can withhold or lose bundles. The app checks every
incoming file and computes the status of each bundle locally. The unsigned timestamp can extend expiry.

If the app's own ASM node gives no outcome for a past bundle, then the app shows the outcome that the coordinator
found and marks it "unverified". Such a status rests on trust in the coordinator.

- **What a dishonest coordinator can show:** a false Enacted, Canceled or Superseded for a bundle whose sequence
  number is used, always marked "unverified". It can also give no outcome, so that the bundle keeps Outcome unknown.
- **What it cannot do:** show an outcome without the mark, replace an outcome of the app's own ASM node, change a
  status that the newest ASM state decides, or enable signing, sending, canceling or another sequence number.
- **What signers should do:** before they rely on an "unverified" outcome, check the current values in the ASM or
  ask an admin whose app shows the outcome without the mark.

The configured ASM endpoint is trusted for the N/N key history used to verify false-claim reports.
Each signer checks a version 2 report against their own Electrum server during review and again before signing.
The report must cover every claim input exactly. A confirmed ACK establishes fault for one operator under PRD 07,
so that operator’s claims may precede or follow the ACK.
We link operators by equal claim output 3 (CPFP) scripts instead of the contest proof output suggested by PRD 07
because output 3 needs no search over deposit indexes and the contest’s N/N signature covers the claim txid and
thus all its outputs.
Transactions are grouped by operator and ACK evidence before size splitting. This can produce more transactions
than PRD 06’s size-only rule. The operating assumption is that one operator turns faulty at a time.

### Block payouts invariants

The full list is in [Payout admin local database](../specs/payout-admin-local-database.md#invariants).

- **Signing:** if the app asks the Ledger to sign a block payouts transaction, then the PSBT is verified, and right
  before the prompt every claim passes the check against the signer’s own Electrum server again.
- **Verified:** if a PSBT is shown as verified, then this app has checked, since it started, false-claim reports that
  cover every claim input of the PSBT against its own Electrum server (`VerifiedClaims` in `payout-admin-core`).
  It does not promise that the transaction can still confirm; a PSBT whose input is spent in another confirmed
  transaction is removed from the screens.
- **No stored false-claim reports:** if a false-claim report reaches a co-signer, then it came outside the app.
  Bundle files and the coordinator carry no false-claim report and no "verified" mark, so “verified” is always set
  by the app that shows it.
- **Inputs:** if a PSBT is accepted into a local database or by the coordinator, then the amount and script of every
  input equal the spent output that the receiver’s Electrum server reports. The coordinator checks each upload
  and trusts the immutable spent outputs in its stored copy.
- **Unsigned transaction:** if a PSBT exists, then its unsigned transaction never changes; merges add signatures only.
- **Coordinator:** if the coordinator is dishonest, then it can withhold or delay bundles, but it cannot change what
  a signer signs or mark anything verified. Each app checks incoming data before merging it into its own bundles
  or Past list. An exact match with a local bundle can be skipped.
  The coordinator does not broadcast; every app broadcasts a fully signed PSBT through its own Electrum server.

```mermaid
flowchart LR
  HW[Hardware wallet]
  React[React webview]
  Tauri[Tauri Rust]
  Orch[Orchestrator]
  DB[(Postgres)]
  BTC[Bitcoin RPC]
  ASM[ASM RPC]
  ELEC[Electrum]

  React -->|IPC no secrets in prod| Tauri
  Tauri -->|USB / HID| HW
  Tauri -->|HTTPS bearer token| Orch
  Tauri -->|RPC| BTC
  Tauri -->|RPC| ASM
  Tauri -->|SSL| ELEC
  Orch -->|RPC| ASM
  Orch -->|Payouts| ELEC
  Orch --> DB
```

The desktop reads the ASM and Bitcoin directly, so a signer can check governance state and broadcast without
trusting the orchestrator. The Orchestrator URL can be set in every node mode. The desktop keeps the governance token in Rust and sends it only to the issuing URL. Without `DATABASE_URL` the orchestrator uses memory, unless `ORCHESTRATOR_PROFILE=production`, where it refuses to start.

## Top risks (Wave 2 mitigations)

| Risk | Mitigation |
|------|------------|
| Malicious coordinator supplies a different action | The app derives the ID and role and verifies signatures. Review the action before signing. |
| Well-known test mnemonic in production | R1.1 per-signer capability: the software mnemonic signer is rejected on mainnet (`allowed_on` = regtest/testnet/testnet4/signet), only a hardware signer is allowed on mainnet; the mnemonic-signing IPC is off in release builds (`ALLOW_DEV_MNEMONIC_SIGNING` / `dev_secrets.rs`, P-040). Reveal key is a per-broadcast ephemeral key (R1.0) |
| Mnemonic / raw key exfil via XSS | P-003 + P-040: dev signing IPC off in release (Track A) |
| Supply-chain compromise | P-011 audit/deny/lockfile |
| Cross-authority data leak | Role-scoped sessions, lists and uploads |
| Duplicate ASM sends | No shared send lock. Coordinate before sending. Both pairs can cost fees. |
| Commit inputs reused | The wallet reserves inputs in memory and settles uncertain commits like ordinary sends. Restart loses reservations. |

## Accepted risks

- **Lost reveal.** A confirmed commit may become unspendable. Save both raw transactions on failure and [check delivery](runbook.md#incidents). There is no automatic retry.
- **Removed signer retains access until logout or session expiry** (24 hours by default). The token can list and upload bundles for its role. Only signatures from current signers are admitted on upload.
- **A claim can end up in a second bundle if a bundle syncs in while the Block payouts page is open.** The page reuses the verification it made when it opened and does not see bundles that arrive afterwards. Two pending transactions then spend the same claim connector, and the app marks the claim input "Also in another pending transaction". At most one of them can confirm; the other disappears when its inputs are spent. The cost is extra signing work for the admins, not funds.
- **The configured Electrum server is trusted (PRD 05/06 §2.1).** A dishonest server can fabricate contest and ACK transactions and claim they are mined with six confirmations. A false-claim report can then pass `report::verify_report` in `payout-admin-core`, which trusts the server’s answers about inclusion and depth without verifying Merkle proofs or block headers. The server alone cannot spend Bitcoin. Blocking a payout still requires a real unspent connector, fee funding, and an admin quorum with device approvals. Remote Electrum URLs require `ssl://`, with plaintext `tcp://` allowed only on loopback, so trust ends at the configured server. A future mainnet-only defense would verify inclusion using `blockchain.transaction.get_merkle` and verify depth against a proof-of-work header chain anchored at a hardcoded checkpoint.

## Out of scope (Wave 3+)

- Signed releases all platforms (P-011 full). At handover the release workflow signs `SHA256SUMS` only if a PGP key is in the CI secrets, and the only published key is `release-keys/test-signer.asc`, a test key. macOS builds are signed ad-hoc and not notarized. See [Release Signing](../external/release-signing.md).
- Shared types codegen (P-043)
- Event-sourced audit log (P-031)

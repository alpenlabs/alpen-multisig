# Threat model (P-051) — summary

**SSOT (security — assets & risks):** Pair with [`specs/signer-safety-model.md`](../specs/signer-safety-model.md) for signer UX principles. This doc covers threats and mitigations; signer-safety covers what the signer must verify. Read both; do not duplicate.

## Assets

- Signer Admin ID keys (hardware wallet; software mnemonic on regtest/testnet/signet only)
- Admin Wallet keys that pay broadcast fees (hardware wallet, BIP-86)
- Per-broadcast envelope key (random, in memory only, never persisted)
- Session bearer tokens (authority-scoped, in orchestrator memory)
- Proposal `action_hex` and collected signatures (orchestrator database)

## Trust boundaries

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

- **Signing:** the app asks the Ledger to sign a block payouts transaction only if, in the same signing call, its
  report covers the transaction’s claim inputs exactly and every claim passes the check against the signer’s own
  Electrum server. The inputs are checked against the chain at the same time. This holds for the signer’s own
  transactions and for pending ones.
- **Verified:** a pending transaction shown as verified has a report that covers its claim inputs exactly (checked
  on every list load), and every claim passed the Electrum check once this session. It does not promise that the
  transaction can still confirm; the coordinator removes pending transactions whose inputs are spent in a
  confirmed transaction.
- **Stored reports:** the app attaches only reports cut down to exactly the transaction’s claims. The coordinator
  stores at most one report per transaction, never replaces it, and never verifies it.
- **Coordinator:** a stored report is only a candidate. No signer treats it as verified before checking it.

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
  Orch -->|RPC| BTC
  Orch --> DB
```

The desktop reads the ASM and Bitcoin directly, so a signer can check governance state and broadcast without
trusting the orchestrator. The Orchestrator URL can be set in every node mode. The desktop keeps the governance token in Rust and sends it only to the issuing URL. Without `DATABASE_URL` the orchestrator uses memory, unless `ORCHESTRATOR_PROFILE=production`, where it refuses to start.

## Top risks (Wave 2 mitigations)

| Risk | Mitigation |
|------|------------|
| Malicious backend returns wrong proposal | P-005 hash verify (Track F) |
| Well-known test mnemonic in production | R1.1 per-signer capability: the software mnemonic signer is rejected on mainnet (`allowed_on` = regtest/testnet/testnet4/signet), only a hardware signer is allowed on mainnet; the mnemonic-signing IPC is off in release builds (`ALLOW_DEV_MNEMONIC_SIGNING` / `dev_secrets.rs`, P-040). Reveal key is a per-broadcast ephemeral key (R1.0) |
| Mnemonic / raw key exfil via XSS | P-003 + P-040: dev signing IPC off in release (Track A) |
| Supply-chain compromise | P-011 audit/deny/lockfile |
| Cross-authority data leak | P-002 session + proposal scope |
| Coordinator/UI desync on broadcast | P-066 desktop execute + PATCH metadata |
| UTXO double-selection: two commits (or a commit and a send) spend the same coin, so one bundle is replaced and its reveal — whose envelope key is already evicted — can never land | In-memory reservation of every built tx's inputs before the wallet lock is released; a failed broadcast is settled from the broadcaster's typed answer, and what stays open (ambiguous, undelivered, reveal missing) by the desktop settle loop: found → recorded, absent at every source for 3 checks over 10 min → released and `failed`, commit live + reveal missing → reveal resubmitted. `claim_broadcast` also returns 409 while another approved proposal of that authority is in flight. A proposal that is no longer approved does not count. A `commit_broadcasted` row with no txids older than 10 minutes can be re-claimed and does not block the authority; a row with TXIDs can be released after ten minutes when the indexed node finds every pair abandoned or foreign. Release preserves a concurrent claim or registration. A sender retaining signed transactions can still broadcast later and race the next proposal for its sequence number. The desktop offers send again on that empty claim only once it is past the window (`broadcast_claim_stale`, on the server clock); inside it, the row reads in flight to every signer. Documented limits: reservations and absence counters are in memory (an app restart forgets them); a recorded tx dropped without a conflict keeps its inputs looking spent until the session is rebuilt; a commit chained on unconfirmed change dies with its parent. See the [broadcast specification](../specs/proposal-broadcast-commit-reveal.md) |

## Accepted risks

- **A queued update without an orchestrator record is invisible online.** An update created, signed and sent entirely on the manual screen takes effect at its activation height. Nobody can see or cancel it online. This breaks PRD 01 item 12. Covering it requires listing the ASM queue in In progress and accepting cancels for targets without a record.
- An offline cancel leaves the target marked Superseded online. A zero-depth update sent manually also ends as Superseded online even though it took effect.
- A cancel created online but sent on the manual screen ends as Expired online, and its target as Superseded, although the cancel worked. This predates the ASM check.
- Cancel sign and send screens omit the deadline. A cancel must be mined before the activation height.
- Equal updates cannot be distinguished in the queue. A lagging ASM can show Open after the role used the number.
- Send progress can be ahead of the chain after a reorganization. Reorganizations deeper than six blocks are not handled.
- Some refusals unrelated to an active send still say “broadcast already in progress: …”. Creating a new update offline is unavailable.

- **Removed signer retains some access until session expiry.** A governance bearer token remains valid until logout or expiry (24 hours by default). A removed member can still read proposals and make coordination requests in the session's authority. Update creation, cancel creation and approval store a signature only after verifying the SPS-65 message and current membership of the signing key. Approve may relay another current member's valid signature. A new cancel must match its target's decoded update and queue ID. Follow-up: re-check membership on the write endpoints that store no signature.
- **The configured Electrum server is trusted (PRD 05/06 §2.1).** A dishonest server can fabricate contest and ACK transactions and claim they are mined with six confirmations. A false-claim report can then pass `report::verify_report` in `payout-admin-core`, which trusts the server’s answers about inclusion and depth without verifying Merkle proofs or block headers. The server alone cannot spend Bitcoin. Blocking a payout still requires a real unspent connector, fee funding, and an admin quorum with device approvals. Remote Electrum URLs require `ssl://`, with plaintext `tcp://` allowed only on loopback, so trust ends at the configured server. A future mainnet-only defense would verify inclusion using `blockchain.transaction.get_merkle` and verify depth against a proof-of-work header chain anchored at a hardcoded checkpoint.

## Out of scope (Wave 3+)

- Signed releases all platforms (P-011 full). At handover the release workflow signs `SHA256SUMS` only if a PGP key is in the CI secrets, and the only published key is `release-keys/test-signer.asc`, a test key. macOS builds are signed ad-hoc and not notarized. See [Release Signing](../external/release-signing.md).
- Shared types codegen (P-043)
- Event-sourced audit log (P-031)

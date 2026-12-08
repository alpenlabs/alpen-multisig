# Spec: Proposal Broadcast via Commit + Reveal

## Objective

Define the production broadcast flow for approved proposals using the ASM commit/reveal envelope model, including transaction building, confirmation gating, reveal broadcast, and operator-facing UX/safety behavior.

This spec ensures quorum-approved proposals can move from offchain coordination to onchain execution with clear status transitions and manual fallback support.

## Scope

### Included

- Broadcast flow for `approved` proposals only.
- Construction of both:
  - `commit` transaction (funding/output anchor for reveal spend).
  - `reveal` transaction (carries SPS payload/witness data).
- Ordered execution (R1.0.1):
  - Build **and sign** the commit + reveal bundle before broadcasting either.
  - Broadcast commit→reveal — atomically via `submitpackage` when supported, otherwise sequentially.
  - Confirm.
- **Orchestrator** coordination API (claim + progress reporting).
- **Desktop** on-chain execution (prepare preview + commit/reveal submit).
- Lifecycle/state updates after each broadcast stage.
- Manual fallback artifacts (hex bundle export/copy).
- Error handling and retries for Bitcoin node/network failures.

### Not included

- Re-defining SPS-50/SPS-51/SPS-65 validation rules.
- Recomputing threshold signature validity beyond protocol/parsing checks already provided by Alpen/Strata crates.
- Mempool policy tuning beyond baseline fee-rate input and standard rejection handling.
- A new long-running indexer architecture (this spec only defines required checks/contracts for status refresh).

## Requirements Alignment

- **Orchestrator remains coordination-only** (PRD backend guidelines §1):
  - Proposals, signatures, quorum/off-chain lifecycle.
  - Broadcast **metadata** (`broadcast_status`, txids, errors) via `claim` + `PATCH`.
  - Does **not** submit Bitcoin transactions or hold the production operator key.
- **Desktop owns execution** (PRD UI + `docs/2-discovery/01-conceptual-overview.md` §6.5):
  - Commit/reveal construction and RPC submit from Tauri (`broadcast_env` process config).
  - **R1.0 (current):** The SPS-50 envelope key is a **per-broadcast ephemeral key** generated in-memory (`generate_ephemeral_envelope_keypair`, OsRng). It is never persisted, never seed-derived, and discarded after the reveal is signed. The reveal change output is redirected to an Admin Wallet internal address (`WalletService::reveal_change_address`) so no funds are stranded on the throwaway key. The commit **funding** tx is still software-signed by the mnemonic session (`BdkAdminWalletMnemonic`); `WalletSession` no longer caches an envelope keypair. See [`admin-wallet-ephemeral-reveal-key.md`](./admin-wallet-ephemeral-reveal-key.md).
  - **R1.0.1 (current — crash window closed):** The commit **and** reveal are both built and signed *before* either is broadcast; the ephemeral key is dropped immediately after the reveal is signed. The pair is then broadcast commit→reveal via `submitpackage` (Bitcoin Core 24+) when available, otherwise sequentially (`sendrawtransaction` commit then reveal). The reveal is built from the **local** signed commit `Transaction`, so the previous `getrawtransaction` round-trip is gone. The signed reveal is held in a session-scoped **in-memory** store keyed by `action_id` and re-broadcastable via the `proposals_resubmit_reveal` IPC command (no key needed). See [`admin-wallet-presign-commit-reveal.md`](./admin-wallet-presign-commit-reveal.md).
  - **Residual limitation (R1.0.1):** No durable cross-process persistence. `submitpackage` atomicity means a crash leaves nothing on-chain (clean retry); the in-memory store + resubmit covers live-session transient failures. A hard process crash on the **sequential-fallback** path (pre-24 node) between the commit and reveal sends is an accepted, documented limitation. Durable persistence (orchestrator-stored reveal) is a possible future hardening, out of scope for R1.0.1.
  - Pre-R1.0 history: Phase 3.5 folded the key into `m/86'/0'/73'/2/0`; Phase 3.7c cached it in `WalletSession`. Both superseded by R1.0.
- **Signer safety:**
  - Broadcast is only enabled after quorum is reached.
  - UI shows high-signal confirmation and deterministic artifacts before sending.
- **Manual survivability:**
  - Users can copy/export broadcast bundle (`commit`/`reveal` hex + metadata) and broadcast externally if coordination or node path is degraded.

## State Model

Canonical states remain:
- `pending`
- `approved`
- `enacted`
- `canceled`
- `expired`

Broadcast state semantics for `approved` proposals:
- `approved` means quorum reached and broadcast-eligible.
- During broadcast processing, proposal remains `approved` but exposes broadcast sub-status in API response (see below).
- `enacted` is set only when ASM canonical state satisfies the proposal action post-conditions (signer set / threshold / `last_seqno`), typically after the confirmation-delay queue executes — not when the reveal tx reaches Bitcoin confirmation.

### Broadcast Sub-status (response field)

Optional `broadcast_status` on proposal/broadcast DTOs:
- `idle` - no broadcast attempt yet.
- `commit_broadcasted` - commit sent to network.
- `commit_confirmed` - commit mined and reveal can be sent.
- `reveal_broadcasted` - reveal sent to network.
- `reveal_confirmed` - reveal mined; proposal stays `approved` until ASM enactment is detected.
- `failed` - latest attempt failed (with reason code/message).

This field is operational metadata and does not replace canonical proposal lifecycle state.

## Product Flow

### Entry

- User opens proposal in `approved` state from dashboard and lands on broadcast screen.
- Screen loads proposal payload + signatures; Tauri prepares fee/commit preview **locally**.

### Step 1: Prepare (desktop)

Tauri `proposals_prepare_broadcast`:
- Validates proposal is `approved` (via orchestrator `GET`).
- Generates a fresh ephemeral envelope keypair in-memory; builds **indicative** commit address and fee estimate using local Bitcoin RPC.
- Returns commit address and sats to the UI (no network submit). The displayed address is **indicative** — a new ephemeral key is generated at broadcast time, so the preview address will differ from the final on-chain commit address. The UI labels this section "Commit TX (preview)" accordingly.

### Step 2: Claim + broadcast (desktop + orchestrator)

On user confirmation (`Broadcast`):

1. `POST /proposals/:action_id/broadcast/claim` — orchestrator atomically sets `broadcast_status = commit_broadcasted` (or `409` if already claimed).
2. Tauri builds **and signs both** the commit and the reveal locally, drops the ephemeral key, and stores the signed reveal (`PendingReveals`).
3. **Pre-register (#516).** Before anything reaches the network, `PATCH /proposals/:action_id/broadcast` reports `commit_broadcasted` — the status the claim already set — **with both `commit_txid` and `reveal_txid`** (the backend keeps txids with `COALESCE`). The report is retried (3 attempts); if it still fails, nothing is broadcast: the commit's coins are released, the pending reveal is dropped, and `failed` is reported (best effort). A bundle the orchestrator cannot track would otherwise be unrecoverable once its later reports failed.
4. Tauri broadcasts commit→reveal (`submitpackage` if available, otherwise sequential `sendrawtransaction`), then reports `reveal_broadcasted` (retried and logged; never `failed` once the bundle is on the network — see the reservation section), and a background watcher applies the settle rule (see "Settling what the broadcast left open") until the reveal is mined — reporting `reveal_confirmed`, leaving `proposal_status` as `approved` — or the bundle drops out of the network. The intermediate `commit_confirmed` report is not sent (both txs confirm together; the PATCH contract enforces no sub-status ordering).
5. UI re-fetches `GET /proposals/:action_id` and displays **persisted** fields (no hard-coded status strings). Its confirmation poll reads `commitTxid`/`revealTxid` from the row, which are present from step 3 on.
6. On `GET /proposals` or `GET /proposals/:action_id`, the orchestrator reconciles: a row at `commit_broadcasted`, `commit_confirmed`, `reveal_broadcasted` or `failed` whose mined reveal carries the proposal is promoted to `reveal_confirmed` (so a bundle whose later reports never landed still converges), and `approved` + `reveal_confirmed` rows become `enacted` when ASM post-conditions match (coordination hygiene only).

### Step 3: Finalize UX

- UI shows success with reveal txid and copy links/artifacts.
- Dashboard shows proposal under enacted grouping when coordinator state matches on-chain outcome.

## API Contract (orchestrator `/api/v1`)

### 1) Claim broadcast

`POST /proposals/:action_id/broadcast/claim`

- Validates session authority matches proposal.
- Validates `approved` + threshold snapshot (P-035).
- Atomically transitions `broadcast_status`: `idle` → `commit_broadcasted`.
- Returns updated `Proposal` JSON.

### 2) Report progress

`PATCH /proposals/:action_id/broadcast`

Request body:

```json
{
  "broadcastStatus": "commit_confirmed",
  "proposalStatus": null,
  "commitTxid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "revealTxid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "broadcastError": null
}
```

- Desktop reports each phase after local Bitcoin steps. A `proposalStatus` other than `enacted`
  returns HTTP 400. A valid report for a non-approved proposal returns the current row with HTTP 200.
  Enactment requires a confirmed reveal and the existing ASM check.
- Returns updated `Proposal` JSON.

### 3) Read proposal status

`GET /proposals` and `GET /proposals/:action_id` include `broadcastStatus`, `commitTxid`, `revealTxid`, `broadcastError` when present, `broadcastClaimStale` (see "One broadcast in flight per authority"), and `broadcastAttempts` — every commit + reveal pair sent, oldest first (see "Another signer's commit + reveal").

### 4) Register another signer's pair (#605)

`POST /proposals/:action_id/broadcast/attempts` with `{ "commit_txid": "hex", "reveal_txid": "hex" }` (64-char txids).

- Same checks as the claim: session authority, `approved`, threshold snapshot, sequence number still open.
- `409` when there is no pair in flight to send beside, or when the caller already sent a pair for this proposal.
- The caller registering the same pair again returns `200` and leaves the row as it is, so a registration whose response was lost can be retried.
- `409` when the caller already listed `MAX_PAIRS_PER_SIGNER` pairs. The same limit applies to a pair listed by a progress report (a claimer's pre-registration).

### 5) Check before signing another signer's pair (#605)

`GET /proposals/:action_id/broadcast/attempts/check`

- Every check of the registration above that does not need txids; answers `200` with the `Proposal`, or the same `409`s.
- The desktop calls it before the device signs a commit, and claims instead when the answer is that no pair is in flight.
- Returns the updated `Proposal` JSON. See "Another signer's commit + reveal".

## Technical Design

### Orchestrator (`orchestrator-be`)

- **No** `broadcast_tx` module or signing key in server config.
- Application: `claim_broadcast_coordination`, `report_broadcast_progress`, `register_additional_pair`, `check_additional_pair` (#605).
- Repository: `claim_broadcast`, `update_broadcast_status`, `register_additional_pair`, `update_reported_pair_status`, `confirm_tracked_reveal` (#605).
- Bitcoin RPC on server supports readiness, mined-reveal checks and activation heights.

### Desktop Tauri (`desktop-app/src-tauri`)

- `infrastructure/broadcast_env.rs` — process env for RPC/asm config + signing gates (no keypair since R1.0).
- `infrastructure/admin_wallet/ephemeral_envelope_key.rs` — `generate_ephemeral_envelope_keypair()` via OsRng (R1.0).
- `application/wallet_service.rs` — `reveal_change_address()` returns next unused internal address (R1.0).
- `application/proposals.rs` — `prepare_broadcast_bundle`, `broadcast_commit_then_reveal`; generates ephemeral key internally; accepts `reveal_change_spk: ScriptBuf` (R1.0).
- IPC: `proposals_prepare_broadcast`, `proposals_broadcast` (no secrets in React). `proposals_broadcast` resolves `reveal_change_spk` from `wallet_service.reveal_change_address()`.

### In-flight UTXO reservation (desktop, #516)

A signed commit (or send) is invisible to BDK until a wallet sync sees it, and the wallet lock is
released while a hardware signer signs (up to 180 s). Without a guard, a second build in that
window — or seconds later — selects the same UTXO, the two commits are mutually exclusive, and the
loser's reveal is unrecoverable because its envelope key is already evicted.

`WalletService` therefore keeps an in-memory set of reserved outpoints, keyed by the txid that
spends them:

- **Reserve.** Commit funding (`build_and_sign_tx`), Send BTC (`build_send_psbt`) and fee bumps
  (the CPFP child and the RBF replacement in `bump_fee`) skip the reserved outpoints, call
  `finish()`, and reserve the new PSBT's inputs **before** releasing the wallet lock. Commit, Send
  and RBF pass the set to `TxBuilder::unspendable`; the CPFP child leaves reserved coins out of
  its spare funding. An RBF replacement's reservation also covers the inputs of the tx it
  replaces, which it spends by design. The Send estimate honours the same set, so Max and the
  insufficient-funds boundary match the real send.
- **Release immediately** when building or signing fails, when any setup step fails after the
  commit is signed but before the broadcast (`CommitFunding::release`), or when a fee bump is
  aborted before its broadcast (fee lookup error, package-rate shortfall).
- **Record on success.** Once a broadcaster accepts a tx (commit and reveal, Send, fee bump), it is
  inserted into the wallet graph as unconfirmed (`Wallet::apply_unconfirmed_txs`,
  `WalletService::record_broadcast` / `CommitFunding::record_broadcast`) and its reservation is
  dropped: BDK itself treats the inputs as spent, even if no sync ever sees the tx (e.g. the node
  fallback broadcast it while Electrum is down).
- **Settle a failed broadcast from the broadcaster's own answer.** Nothing is looked up afterwards.
  Each broadcaster classifies what happened to **each transaction** it sent
  (`TxBroadcastError::kind`, typed — never matched from message text):

  | Outcome | Node (JSON-RPC) | Electrum |
  |---|---|---|
  | `Accepted` | success, or "already known" | success, "already known", or bitcoind's -27 ("already in block chain") relayed |
  | `Rejected` | the node answered `sendrawtransaction` with a JSON-RPC error object | the server's error carries bitcoind's refusal code, -25 or -26 (see below) |
  | `NotDelivered` | the connection never opened (`reqwest` `is_connect`), or Core's HTTP server refused the request before running any RPC: 401, 403, 404 or 405 without a JSON-RPC error body | `Client::new` failed; or the tx could not even be decoded |
  | `Ambiguous` | anything else: timeout, connection dropped after sending, any other HTTP error without a JSON-RPC error body (5xx), unexpected result; a transport failure of `submitpackage` | any other server error (daemon unreachable or warming up, index not ready, a refusal relayed without its code); any transport error after the request went out; a failed `spawn_blocking` |

  `submitpackage` is asked first. When the node **answers** without taking the whole package — an
  unknown method, a package error, a non-success `package_msg` — part of it may be in the mempool,
  so the node is asked again tx by tx with `sendrawtransaction`, whose answer is definitive per tx
  ("already known" = `Accepted`, so a commit the package already admitted is detected). Only a
  `submitpackage` call the node never answered stays `Ambiguous` (or `NotDelivered`).

  **Electrum servers relay bitcoind's refusal in different shapes**, and only the relayed code is
  read (`relayed_bitcoind_code`), never the text around it: the error's own `code` when it is a
  bitcoind code (`{"code": -26, …}`); Blockstream's electrs (esplora) JSON inside the message
  (`sendrawtransaction RPC error: {"code":-26,"message":…}`); ElectrumX's daemon-error repr
  (`daemon error: DaemonError({'code': -26, …})`). romanz/electrs 0.10 (the regtest stack) relays
  only the daemon's message under its own code 2, and ElectrumX's broadcast refusal names no code:
  those are `Ambiguous`; the node fallback still answers definitively, and a tx left `Ambiguous`
  keeps its coins reserved.

  In the sequential fallback (`sendrawtransaction` commit, then reveal) each tx keeps its own
  outcome: a commit accepted before the reveal fails stays `Accepted`. Across broadcasters, per tx:
  any `Accepted` → `Accepted`; else any `Ambiguous` → `Ambiguous`; else all `NotDelivered` →
  `NotDelivered`; else `Rejected` (`TxOutcome::combine`).

  The **commit's** combined outcome drives the proposal (`submit_commit_then_reveal`,
  `broadcast_manual`):

  | Commit | Coins | Pending reveal | Error (IPC code) | `failed` reported | UI |
  |---|---|---|---|---|---|
  | `Accepted` + reveal `Accepted` | both recorded | kept until confirmed | — | no | success |
  | `Accepted`, reveal not | commit recorded | kept | `RevealNotBroadcast` (`reveal_not_broadcast`) | no | no Retry, no manual panel |
  | `Rejected` | **released at once** | removed (`action_id` / `manual-<sighash>`) | `BroadcastRejected` (`broadcast_rejected`), no hexes | yes | Retry send |
  | `NotDelivered` | reserved | kept | `AllBroadcastersFailed` (`broadcast_unavailable`) **with both hexes** | no | send-manually panel, no Retry |
  | `Ambiguous` | reserved | kept | `BroadcastUncertain` (`broadcast_uncertain`), no hexes | no | "may already be on the network", no Retry |

  The send-manually panel renders only for `broadcast_unavailable`: nothing reached any source,
  the coins stay reserved and the claim stays taken, so broadcasting those exact transactions by
  hand cannot double-spend. It never renders after a rejection, whose coins were released and
  whose claim was reopened. `BroadcastUncertain` carries no hexes on purpose: the tx most likely
  reached a source that did not answer, the reservation already protects its coins, and the row
  converges once the network sees it; handing the operator a manual path for a state nobody can
  read would invite action on a guess.

  A **Send** or **fee bump** follows the same classification for its single tx
  (`WalletService::broadcast_reserved_tx`): `Accepted` → recorded; `Rejected` or `NotDelivered`
  (there is no manual panel for these, and nothing was sent) → released at once and
  `BroadcastFailed`; `Ambiguous` → kept reserved and `BroadcastUncertain` ("may have been sent —
  its coins stay reserved, shown as in flight, until it is settled; do not send again").

  Every screen that sends a bundle — the send and cancel screens and the manual screen — offers a
  fresh send (Retry / Back to signing) only when `offersRetry` holds: never for
  `broadcast_uncertain`, `reveal_not_broadcast`, `bundle_in_flight` or `broadcast_unavailable`.
  The manual path also refuses a second send of the same proposal while its `manual-<sighash>`
  reveal is still stored (`BundleInFlight`, IPC `bundle_in_flight`): that bundle's commit may be
  live, and silently replacing the entry would fund a second commit.
- **When reserved coins come back.** A reservation without a definitive answer (`Ambiguous` send
  or fee bump, `Ambiguous` or `NotDelivered` commit) ends when a wallet sync sees the tx — after
  `apply_update`, every reservation whose txid the wallet graph now holds is dropped, and BDK
  itself treats the inputs as spent — when the settle loop decides it (next section), or when the
  session ends. There is no time grace.
- **Balance.** `get_balance` and `list_utxos` leave reserved outpoints out; `BalanceDto` carries
  them as `reservedSats`, and the wallet panel shows an "N sats in flight" line when it is non-zero.
  The Send estimate and Max use the same set.

Reservations live in memory only and die with the wallet session.

Once the pair broadcast has succeeded, the bundle is on the network and the send succeeds: a failing
`reveal_broadcasted` report is retried (3 attempts) and logged, never reported as `failed` — that
would reopen the claim while the bundle is live — and the txids are returned so the confirmation
watcher starts. The orchestrator already holds both txids from the pre-registration, so its own
reconcile promotes the row once the reveal is mined, even if no later report lands. Errors before
the broadcast, and a commit every answering source rejected, still report `failed`.

The reconcile (`confirm_reveal_if_mined`) checks the stored reveal txid from `commit_broadcasted`,
`commit_confirmed`, `reveal_broadcasted` **and `failed`**: a `failed` row keeps its txids, and if its
reveal is mined the `failed` was a mistake. It is promoted to `reveal_confirmed` (clearing the
error) before the supersession sweep runs, so a proposal whose own reveal consumed the seqno is
never retired as Superseded.

**Known limits (BDK 1.2 and in-memory reservations, documented, not fixed):**

- BDK cannot evict a transaction from its graph. A commit — or any broadcast tx recorded in the
  graph on success — that is dropped from the mempool **without** a conflicting spend keeps its
  inputs looking spent until the session wallet is rebuilt.
- A commit funded from unconfirmed change of an earlier commit dies with its parent if the parent
  is dropped or replaced.
- An `Ambiguous` or `NotDelivered` reservation lives in memory only: an app restart (or the end of
  the session) loses it, and the coins become selectable again even if the tx later lands.
- The settle loop and the absence counters live in the desktop process: a bundle left open is only
  settled while an app that holds its `PendingReveals` entry runs. The row already holds both
  pre-registered txids, so a bundle that did land — or one broadcast by hand from the send-manually
  panel — is still promoted by the orchestrator's reconcile once its reveal is mined.
- The signed reveal exists only on the machine that sent it: another signer cannot resubmit it.
  Once the bundle drops and `failed` lands, any signer can `Retry send` (fresh key, new commit).
- A node without `-txindex` answers "not found" (-5) for a mined tx it no longer has in its
  mempool. The Electrum history still finds it, so a mined tx is never taken as absent while the
  Electrum server answers; with the Electrum server down every check is `Unknown` and nothing is
  decided.
- A source that answers with an explicit rejection is trusted to not hold the tx: the node's
  JSON-RPC error answer, or an Electrum error that carries bitcoind's -25/-26.

### Settling what the broadcast left open (desktop, #516)

The broadcasters' answer settles most broadcasts on the spot. What it leaves open — a send or fee
bump that may be live (`Ambiguous`), a bundle whose commit may be live (`BroadcastUncertain`), one
nothing could deliver (`broadcast_unavailable`, handed over for a manual broadcast), a live commit
whose reveal was not accepted (`RevealNotBroadcast`), or a bundle that simply never confirms — is
settled by **one rule**, by asking every configured source whether it holds the transaction.

- **Lookups** (`TxLookup`, `infrastructure/tx_lookups.rs`), typed per source: `Found` (mined or
  not), `NotFound`, `Unanswered`.
  - Node: `getrawtransaction <txid> true`; JSON-RPC -5 → `NotFound`; any other failure →
    `Unanswered`.
  - Electrum: with the tx at hand, the history of its first spendable output script
    (`blockchain.scripthash.get_history`, which every server implements): listed → `Found` (mined
    when its height is positive); not listed → `NotFound`. With only the txid,
    `blockchain.transaction.get`: `NotFound` only when the error relays bitcoind's -5
    (`relayed_bitcoind_code`, the same formats as the broadcast rule). No free-text matching.
  - Combined: `Found` if any source found it; `Absent` only if **every** source answered
    `NotFound`; otherwise `Unknown`.
- **Rule** (`AbsenceTracker`, `application/tx_settle.rs`): `Found` → live; `Absent` on 3
  consecutive checks spanning at least 10 minutes → gone; `Unknown` → no change, and the absence
  count starts over. The window is far beyond propagation and indexer lag (seconds) and short
  enough that a dropped bundle's coins and claim come back in the same session. Overridable with
  `SETTLE_ABSENCE_CHECKS` / `SETTLE_ABSENCE_WINDOW_SECS` (regtest tests).
- **Sends and fee bumps** (`WalletService::settle_unsettled`): found → recorded in the wallet
  (its inputs stay spent); gone → its reservation is released.
- **Stored bundles** (`proposals::settle_bundle`, every `PendingReveals` entry):

  | Reveal | Commit | Action |
  |---|---|---|
  | mined | — | record both in the wallet; report `reveal_confirmed`; stop tracking |
  | found | — | record both; report `reveal_broadcasted` if the row is behind (this also sets a mistaken `failed` right) |
  | absent | found | record the commit; **resubmit the stored reveal** (`resubmit_reveal`: Electrum first, node fallback; "already known" = success; no key needed); report `reveal_broadcasted` |
  | not found | gone | release the commit's coins; report `failed` with `broadcastError` `dropped: the bundle is no longer in the mempool or the chain`; stop tracking |
  | anything else | | nothing |

  Reports go only to a row that still carries this bundle's reveal txid (another signer may have
  retried with a new bundle; then only the coins are settled), and only while the proposal is
  approved; a row already at `reveal_confirmed`, or no longer approved, ends the tracking. A report
  that does not land — `failed` included, retried 3 times per check — keeps the bundle tracked and
  is retried on the next check; with no orchestrator session nothing is reported and the bundle
  stays tracked. A `manual-<sighash>` bundle has no row: it is only settled for its coins.
  `RevealNotBroadcast` is cured by the resubmit; a `broadcast_unavailable` bundle someone sent by
  hand is found, and one nobody sent becomes `failed` after the window, with its coins back.
- **Where it runs.** A settle loop spawned at app start (`commands::proposals::spawn_settle_loop`)
  runs one pass every 30 s (`SETTLE_INTERVAL_SECS`) over the current wallet session's unsettled
  sends and bumps and every stored bundle; a pass with nothing open does no I/O. It builds the
  lookups and broadcasters from the current node config and reports with the current orchestrator
  session (`orchestrator_auth::authenticated_client`). After a successful broadcast the send
  command also starts a watcher (`await_reveal_confirmation`) that applies the same rule every
  `BROADCAST_CONFIRM_POLL_MS` until the bundle is mined or dropped, or `BROADCAST_CONFIRM_TIMEOUT_MS`
  hands over to the loop; a source that does not answer is just another open check, never an error.
- **Orchestrator side.** A `failed` row whose reveal is mined is promoted by the reconcile (step 6
  of the flow), so a `failed` reported for a bundle that still landed is never retired as
  Superseded.

### One broadcast in flight per authority (orchestrator, #516)

1. If a row is set to `reveal_confirmed`, then at the time of the write either the Bitcoin node verified the mined reveal spends the row's commit and carries its action, sequence number and quorum signatures, or the ASM tip queue contained the same update and the signing role had used its number. The queue supplies the update ID and activation height. A queue match alone cannot identify the winning transaction.
2. If a report names a reveal that is in a block but does not carry the proposal, then the report is refused and nothing is stored.
3. If a row has been in flight for more than 10 minutes and the node answers, for every pair of the row, that the pair is abandoned or foreign (as defined below), then the next read or claim sets the row to `failed`.
4. If the Bitcoin node cannot answer, then no row is released on Bitcoin evidence. If neither node supplies confirmation evidence, then no row is confirmed.
5. If a proposal is not approved, then a report changes nothing.
6. If a report asks for a proposal status other than `enacted`, then the report is refused.

Rows confirmed before this change are not re-checked. A chain reorganization after the write is not re-checked either.
The production node supplies the decoded transaction. Only test doubles can return `tx: None`,
in which case `first_mined_pair` skips `reveal_carries_proposal`.

An approved row is in flight at `commit_broadcasted`, `commit_confirmed` or `reveal_broadcasted`.
A read checks for a mined winner before considering release. A claim considers release for the
authority's approved rows before running the claim gate. Age is measured from `broadcast_claimed_at`,
or from `updated_at` when only reports have been received. Reports never set the claim time.

- A pair is **abandoned** when the indexed node finds the commit in neither mempool nor block,
  or finds the commit in a block and the reveal in neither mempool nor block.
- A pair is **foreign** when the node finds the reveal in a block and it fails `reveal_carries_proposal`.
  Only this verdict is final for the pair.
- Release checks the row's own TXIDs and every pair in `broadcast_attempts`. An RPC failure,
  timeout, syncing index or mempool still loading keeps the row in flight. An empty row without a
  claim time follows the same age and node-readiness checks. An empty claim with a timestamp stays
  under the existing claim gate.
- The conditional write checks approval, broadcast status, both TXIDs, claim time and `updated_at`.
  A fresh claim or a pair recorded during the lookups survives. Release keeps the attempts and sets
  `broadcast_error` to `dropped: the bundle is no longer in the mempool or the chain`.

**Known limits**

- The orchestrator knows only TXIDs and cannot prove an abandoned pair can no longer be mined.
  A sender who still holds the signed reveal, or the signed commit and reveal, can broadcast after
  release and after another proposal claims the authority. The proposals race for the sequence
  number. The loser pays fees and may need new signatures. While the proposal remains approved,
  reconciliation can correct the row's labels when a late listed reveal is mined. The release
  accepts this race deliberately to avoid blocking the authority indefinitely. A wrong “nowhere”
  from the single node leads to the same race.
- An unanswered node lookup, repeated empty claims or fake reports (up to ten minutes each),
  a commit left unmined in the mempool (including a report naming someone else's unmined
  transaction), a signer who really broadcasts pairs, or an unavailable ASM RPC can still block
  the authority.
- A proposal sent through the Manual proposal screen while its row is stuck can end as
  `superseded` although it executed.

`claim_broadcast` is still one conditional `UPDATE`. It takes the row only when both are true:

- This proposal is `idle` or `failed`, or it is `commit_broadcasted` with both txids null and
  `broadcast_claimed_at` at least 600 seconds old (`CLAIM_STALE_AFTER`). The desktop claims before
  the device signs (up to 180 seconds), so a slow confirm does not lose the row. A missing
  timestamp is not old.
- No other **approved** proposal of the same `authority` is in flight: `commit_confirmed`,
  `reveal_broadcasted`, or `commit_broadcasted` with a txid or a claim inside that window. A
  proposal that is no longer approved (`superseded`, `expired`, `canceled`, `enacted`) does not
  count: closing it leaves `broadcast_status` unchanged, and reconcile does not walk those rows.

An empty `commit_broadcasted` claim older than the window does not block the authority. If it did,
an app that died between the claim and the pre-registration would wedge every later proposal. A
row with a TXID must first leave its in-flight status. `failed`,
`idle` and `reveal_confirmed` do not block. Taking the row sets `broadcast_claimed_at` to now and
clears `broadcast_error` and both txids. A `failed` row keeps its txids until that claim, so a
mined reveal is still promoted; once the retry starts, a crash before the new pre-registration is
an empty claim again. Once that empty claim is past the window, the desktop treats it as a retry:
Send comes back, and it does not say the commit was broadcast. Inside the window the claimer may
still be at the device, so every desktop shows the row in flight.
The conflict text is `a broadcast for this authority is already in flight`.

The column is nullable and is not part of the API payload. The response carries
`broadcast_claim_stale` instead: `true` only for a `commit_broadcasted` row with both txids null and
a claim past the window, the same own-row condition the claim above checks. It is decided on the
server clock, so no desktop's clock can reopen Send early, and a payload without it reads as
`false`. Rows that were already `commit_broadcasted`, `commit_confirmed` or `reveal_broadcasted`
when the column was added copy `updated_at` into it. Postgres locks every proposal of the authority before the update, so two
claims of different proposals cannot both pass.

### Another signer's commit + reveal (#605)

PRD 5.c.ii.3.a. A pair broadcast at a low fee can sit in the mempool while every other signer is
locked out: the claim is taken, and recreating the proposal fails on the sequence number. Any
signer of the authority who has **not** sent a pair for the proposal can send their own beside it.
Every pair carries the same signed payload, so whichever reveal is mined first is the one the ASM
acts on; the others are refused on the sequence number and cost only their fees.

- **Pairs.** Every pair is kept in `broadcast_attempts` (`broadcaster_pubkey`, `commit_txid`,
  `reveal_txid`, `created_at`; key `(action_id, reveal_txid)`). A progress report carrying both
  txids of the pair the row tracks (or of an untagged claim) records the pair with the reporting signer (idempotent), so the claimer's pre-registration
  is the first pair. Pairs registered before #605 are backfilled with no broadcaster.
- **When.** A pair already listed under another signer is refused as such (`409`, "already listed
  for this proposal"). Only beside a pair on its way: `approved` and `commit_broadcasted` with a txid,
  `commit_confirmed` or `reveal_broadcasted` (`decide_additional_pair`). An empty claim is a
  signer still at the device; `idle`, `failed` and a stale empty claim go through the claim. One
  pair per signer: whoever already sent one bumps its fee (CPFP on the reveal change), and the
  desktop holds one stored bundle per proposal. The same signer registering the same pair again
  succeeds without changing the row: it is the retry of a registration whose response was lost,
  and the desktop retries it before broadcasting. A signer's earlier pair whose commit the node finds
  nowhere — neither in the mempool nor in a block, as when the registering session died before
  broadcasting, or the pair was dropped — no longer counts as theirs on its way, so they may register
  another (`abandoned_pairs_of`). Only a node with `-txindex` can answer "nowhere"; without one the
  signer is refused as before. A signer lists at most `MAX_PAIRS_PER_SIGNER` (3) pairs per proposal,
  abandoned ones included (`409`, "the most commit and reveal pairs allowed"): registration takes any
  txids, each pair takes the row over, and every reconcile asks the node about every pair. The limit
  holds for pairs listed by a claimer's pre-registration too (`exceeds_pair_limit`), so claiming and
  reporting `failed` over and over is bounded the same way. A report about the pair the row tracks
  keeps the row's commit txid: only the reveal identifies the pair, and the reconcile checks that the
  mined reveal spends that commit.
- **The row tracks the latest pair.** Registering sets the row's `commit_txid` / `reveal_txid` to
  the new pair, `commit_broadcasted`, claim time now, error cleared — under a row lock. From there
  the new sender's desktop reports on the row as any claimer would; the per-authority gate is
  unchanged, since this proposal is already the authority's in-flight one.
- **Reports about a replaced pair do not move the row.** A `PATCH` whose `reveal_txid` differs from the
  row's leaves the status, txids and error as they are: the earlier sender's settle loop would otherwise
  mark the new pair `failed` or move its status. Its pair is not recorded either: every pair of the
  proposal was already recorded while the row tracked it, or registered, and the import screen reports
  any bundle against the open proposal, so an unknown pair may belong to another action and must not be
  able to confirm this one. A `PATCH` that names no reveal does not change a row that already
  tracks one (an untagged claim still accepts it — that is the pre-registration). The comparison is made
  in the write itself (`update_reported_pair_status`, a conditional `UPDATE`), so a pair registered after
  the report read the row is not overwritten either. The pair is inserted in that same write, and only
  when the update applies: a report that read an empty claim and lost the race is not listed. Txids are
  stored lowercase. The desktop already
  reports only to a row that carries its own reveal txid (`BundleRow::Ours`), and a `failed` report now
  names its pair. A pre-registration is a success only when the response still tracks that reveal; a
  200 that tracks another pair aborts the send before anything is broadcast and reports nothing.
- **Only a reveal that carries the proposal counts.** Registration takes any well-formed txids, so
  the reconcile checks every mined reveal it considers: its first input must spend the pair's commit,
  and its envelope must decode — the way the ASM reads it (`parse_tx`: taproot leaf script,
  `parse_envelope_payload`, SSZ `SignedPayload`) — to this proposal's sequence number and action,
  signed over its sighash by at least `required_signatures` distinct approvers of the proposal, each
  checked with the ASM's own verifier (`reveal_carries_proposal`, `signed_by_quorum`). A mined transaction that does not is ignored, however low its block,
  and a stale row can be released if all its pairs are abandoned or foreign. A pair first reported after it was mined (the manual fallback,
  imported later) still counts: what it carries decides, not when it was registered.
- **A failed pair falls back only to a live one.** A `failed` report for the pair the row tracks,
  when another pair is listed, sets the row back to the newest other pair that may still be on its
  way, at `commit_broadcasted`, and clears the error. A pair whose commit the node finds nowhere
  is abandoned. An inconclusive lookup keeps the pair on its way, since `failed` beside a live pair would stop its
  watchers and reopen the authority's claim gate. With no other pair left, the row becomes `failed`,
  and a fresh claim may send again. A `failed` report never lists its pair: a pair that reached the
  orchestrator is listed already, and one whose pre-registration never landed was never broadcast.
- **Reconcile picks the pair mined first.** `confirm_reveal_if_mined` looks up the row's reveal and
  every listed pair's; the lowest block height wins, and two reveals in one block are ordered by their
  place in it (`getblock`) — the first listed is the one the ASM executed. A tie the node cannot order
  waits for the next read. A lookup the node cannot answer leaves the row alone — "not in a block" is
  the only miss that is skipped, and Bitcoin Core's -5 counts as that only with `-txindex` ("No such
  mempool or blockchain transaction"); without it ("Use -txindex …") or while the index syncs, a mined
  reveal looks the same, so the answer is not taken. The winner's txids are written explicitly, and only while the
  row still tracks the reveal observed on that read (`confirm_tracked_reveal`); a pair registered in between
  waits for the next read. The activation height and the queue id come from the winner.
- **Confirmation comes from the node.** On an unconfirmed row, the orchestrator checks a reported
  reveal before storing the report. A mined foreign reveal gets HTTP 409 and no attempt is listed,
  including a different reveal reported for an already confirmed row.
  A `reveal_confirmed` report for the tracked pair (or a new pair on an empty row) records
  `reveal_broadcasted`. If the reported reveal is mined and carries the proposal, reconciliation
  selects the first mined pair. An unmined reveal or inconclusive lookup waits for a later read.
- **Node requirement.** The orchestrator checks `getindexinfo` once before serving. A missing
  transaction index stops startup with an error naming `-txindex=1`. A syncing index or an
  unreachable node produces a warning and startup continues.
- **Watchers stop on a confirmed row, not on a 200.** The desktop's settle loop and the send screen's
  poll report `reveal_confirmed` and stop only once the row they get back says `reveal_confirmed`;
  otherwise the bundle stays tracked and the next check reports again. The send screen watches the
  pair it sent, not whichever pair the row tracks: it asks the chain about its own txids and reports
  their confirmation. A `failed` row ends the watch whichever pair it names: a failed pair falls back
  to any other the node still has, so none is left. A row confirmed on another signer's pair shows the
  proposal done on the send screen. The settle loop keeps the losing bundle (`NotOurs`): it reports
  nothing, but resubmits the reveal while the commit is live, since mining it is what returns the
  commit output (the ASM refuses it on the sequence number), and stops once it is mined or gone.
- **Txids are validated.** Every txid in a `PATCH` or a registration must be 64 hex chars (`400`
  otherwise). A malformed pair backfilled from before this check is skipped by the reconcile instead of
  holding back the other pairs.
- **An import names the pair it updates.** The import modal sends a txid the row already has when
  the bundle also advances the broadcast status: a report that names no reveal does not move a row
  that tracks one.
- **The import says when it was ignored.** A `PATCH` about a pair the row does not track still answers
  `200`; the detail screen compares the reveal it imported with the one the row tracks and shows a notice
  when they differ — including an import that named no reveal while the row tracks one.
- **Desktop.** The detail screen offers *Send your own commit + reveal* under the in-flight stage
  (`canSendAdditionalPair`) — to a signer with no pair, or to one whose earlier pair this desktop no
  longer keeps (`proposals_has_stored_bundle`), and never when the orchestrator sends no
  `broadcastAttempts` (one that predates the endpoint) — and lists every pair once there is more than one (*Current*, *Sent*,
  *Mined*, *Not used*). The send screen opens with `?pair=additional`; while a pair is in flight it
  prepares a fresh send instead of resuming, and `proposals_broadcast` runs with
  `additional_pair: true` (`SendMode::AdditionalPair`). Before the device signs anything it asks
  `GET /proposals/:id/broadcast/attempts/check`, which runs every check of the registration that does not
  need txids (approved, threshold, sequence number, a pair in flight, no live pair of this signer) and
  answers the same `409`s, so a refusal costs no signature. When the answer is that no pair is in flight
  any more, the send claims the row instead, as an ordinary send. A desktop that still stores a bundle
  for the proposal refuses before asking (`BundleInFlight`): the stored one may be live, and a second
  send would replace it. Otherwise no claim: the pair is
  registered through the endpoint above instead of the pre-registration report — retried (3 attempts)
  like that report, except on a `409`, which is a decided refusal — and nothing is reported on the row
  while the answer is a refusal, so the other signer's pair is untouched. A registration whose answer
  never came back may have landed: the send reads the row, and reports `failed` naming its pair only
  when the row tracks that pair — an empty claim at that point is another signer's. A claim's lost
  pre-registration reports `failed` naming its pair directly: the claimed row is its own. Build,
  reservation, `PendingReveals`, broadcast and settle are unchanged. The detail screen reads again every
  10 s whether this desktop still holds a bundle, since the settle loop can drop one without the row
  changing.
- **Accepted limits.** A pair backfilled with no broadcaster does not lock its sender out. A retry
  after `failed` leaves the earlier attempt listed, so reconciliation still considers it. The pre-check and the
  registration are two calls: the row can move between them, and the registration then refuses after
  the device signed. The per-signer limit counts every pair listed, including a pre-registered pair
  whose broadcast the node refused: a signer whose sends failed three times cannot send this proposal
  again, and another signer has to. A bundle import reports with the importer's session: on an empty claim it tags the
  row and lists the pair under the importer. If the node cannot establish absence,
  a signer whose pair has dropped can remain blocked from registering another pair.
- **Execution checks outside this contract.** The orchestrator does not yet ask the ASM whether a reveal executed.
  - The quorum check uses the proposal's approvers, not the role's `ThresholdConfig` in index order,
    so a member can get a reveal mined with approvals the ASM rejects, and it is confirmed.
  - A reveal without the administration tag, or beyond `max_seqno_gap`, can be confirmed.
  - A read that cannot judge a reveal can still let the sweep retire the proposal.
  - A cancel of a target can lose the race against its target's read.

### Frontend (`desktop-app/src`)

- Route `'/proposals/:actionId/broadcast'`.
- Re-fetch proposal after broadcast (P-062).
- In-flight guard (P-020 partial).

## Manual Fallback

Signers may construct and broadcast commit/reveal without the coordinator when it is down, per PRD §2. When the coordinator is reachable again, progress may be reported via `PATCH` or reconciled manually.

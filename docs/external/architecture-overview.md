# Architecture Overview

## System Context

The Strata Multisig application is a cross-platform desktop tool that enables authorized signers to manage on-chain governance of the Strata bridge and Alpen rollup. The system coordinates signature collection off-chain, constructs Bitcoin transactions embedding governance payloads (SPS-50/51/65), and broadcasts them for the ASM (Administration State Machine) to process deterministically.

![Architecture: keys stay with the signer; Bitcoin and the ASM decide what is valid](./assets/architecture.svg)

Diagram source: [`assets/architecture.excalidraw`](./assets/architecture.excalidraw).

## Governance Model — Five Authorities

Each authority is an independent multisig with its own signer set, threshold, and sequence number. They are fully isolated — no cross-authority data leakage.

| Authority | Role | Key Actions |
|-----------|------|-------------|
| **Alpen Admin** | Rollup governance | Verification keys, admin signer set updates |
| **Strata Admin** | Bridge governance | Safe harbor, verification keys, signer sets, security council, operators, bridge params |
| **Sequencer Manager** | Sequencer ops | Sequencer key rotation |
| **Security Council** | Emergency response | Defcon 1/3 emergency actions |
| **Payout Admin** | Payout operations | `block_payout` — UI mock only: the ASM defines no Payout Administrator role |

## Component Architecture

### 1. Orchestrator Backend

**Role:** Off-chain coordination service only. It does NOT enforce protocol validity rules — that is the ASM's job.

**Allowed:**

- Hygiene checks: malformed input, duplicate signatures, structural consistency.
- Reading the ASM's own state and verifier, to keep its records in step with the chain:
  - Signer-set membership and thresholds are read from the ASM.
  - When a reveal is mined, the orchestrator checks its signatures with the ASM's own `verify_threshold_signatures`. That way it can tell which of several competing reveals counts.
  - A proposal whose sequence number the ASM has already used is marked `superseded`.

**Forbidden:** Writing its own version of any SPS-65 validity rule. Everything it checks comes from the ASM crates or the ASM's RPC.

**API Surface (`/api/v1`):**

- Health and readiness. `/ready` checks only the Bitcoin RPC.
- Sign-in: `/auth/challenge`, `/auth/verify` and `/auth/logout`.
- Proposals: list, create, get, approve, mark approved, and next sequence number.
- Broadcast coordination: claim, report progress, and additional pairs.
- Cancel proposals.

The full list, with request and response bodies, is in the [API Reference](./api-reference.md).

**API Security:**

- Sign-in goes through `/auth/challenge` and `/auth/verify` and returns a bearer session bound to one authority. At sign-in, the ASM confirms the signer is in that authority's signer set.
- Sessions live in memory and last 24 hours by default. As a result, the orchestrator runs as a single instance.
- Proposal mutations carry signer signatures per PRD, and the ASM verifies them at enactment.

**Data Identity:**

- `ActionId = hash(MultisigAction, SeqNo)` — deterministic, idempotent
- `SeqNo` is `u64`, allows gaps (not strictly sequential)
- Duplicate `(MultisigAction, SeqNo)` pairs are rejected

**Proposal Lifecycle:**

A proposal has two independent states. `status` is where it sits in its lifecycle. `broadcast_status` is where its commit/reveal pair is on Bitcoin.

![Proposal lifecycle: a proposal ends in one of four states; only Enacted changes governance](./assets/proposal-lifecycle.svg)

Diagram source: [`assets/proposal-lifecycle.excalidraw`](./assets/proposal-lifecycle.excalidraw).

**State Reference:**

| Status | Description |
|---|---|
| **Pending** | Created and collecting signatures off-chain. Expires after `PROPOSAL_EXPIRY_DAYS` (7 by default). |
| **Approved** | Quorum reached and marked approved. It may be broadcast, and its progress is tracked in `broadcast_status`. Approved proposals do not expire. |
| **Enacted** | The ASM applied the change, which is irreversible. When that happens depends on the action:<br>• **Queued updates:** at `activation_height`, which the reveal sets by adding the confirmation depth.<br>• **Sequencer Manager updates and Defcon 1:** in the block where the reveal is mined. |
| **Canceled** | A cancel proposal for it was enacted on the ASM during the queue window. This is not possible for actions that apply immediately. |
| **Expired** | Still pending when its window ran out. Only pending proposals expire. |
| **Superseded** | The authority's on-chain sequence number moved past this proposal's, so the ASM will refuse it. |

**Broadcast status:** a broadcast normally moves through these states:

1. `idle`
2. `commit_broadcasted` (claimed, or commit sent)
3. `commit_confirmed`
4. `reveal_broadcasted`
5. `reveal_confirmed`

At any point it can end in `failed` instead.

The commit and reveal are sent together as one package. Several signers can each register their own pair, and the ASM acts on whichever reveal is mined first.

All states are visible only to signers of the proposal's authority. [Proposal lifecycle states](./proposal-lifecycle-states.md) shows what each state looks like in the app.

### 2. Desktop Application

**Tauri Shell:** Rust process managing IPC commands, signing operations, and system-level operations. Key material stays in the Rust/device boundary; the React frontend receives only non-secret response fields.

**React Frontend:** UI layer for all signer interactions.

**Navigation:**

```
Wallet Connect → Authority Select → Authenticate → Proposals dashboard
```

| Route | Screen |
|---|---|
| `/` | Connect wallet, choose authority, sign in |
| `/proposals`, `/proposals/:actionId` | Dashboard and proposal detail |
| `/proposals/create` | Create a proposal |
| `/proposals/:actionId/sign`, `/proposals/:actionId/broadcast` | Sign, and send the commit/reveal pair |
| `/proposals/:actionId/cancel` (+ `/sign`, `/broadcast`) | Create, sign and send a cancel proposal |
| `/manual` | Manual fallback: build the transaction, collect signatures and send it without the orchestrator |
| `/block-payouts` | Payout Administrator `block_payout` screens: UI mock with sample data |

**Key Frontend Constraints:**
- Never expose private keys in UI state, logs, or storage
- Authority labeling required on every action form
- Quorum progress (`collected / required`) always visible for pending actions
- Support copy/paste signature workflows for manual fallback
- Deterministic payload summary before hardware wallet signing prompt
- Explicit fee inputs for broadcast (0.1 sat/vB increments, max 10,000 sat/vB)

### 3. Hardware Wallet Integration

The application integrates with hardware wallets for secure key management and signing:

- **Admin ID:** signs governance actions and session challenges.
  - Path: BIP-84 P2WPKH at `m/84'/0'/73'/0/0`, or `m/84'/1'/73'/0/0` on a Ledger off mainnet.
  - The signer can verify the address on the device.
- **Admin Wallet:** pays broadcast fees.
  - Path: BIP-86 Taproot account at `m/86'/0'/73'`, or `m/86'/1'/73'` on a Ledger off mainnet.
- **Signing:** Bitcoin `signMessage` over a human-readable message that the device displays.
- **Supported devices:** Trezor (Model T, Safe 3, Safe 5, Safe 7) and Ledger (Nano S Plus, Nano X). Details are in the [Hardware Wallet Matrix](./hardware-wallet-matrix.md).

## Protocol Integration Points

### SPS-50 — Transaction Header (OP_RETURN)

```
OP_RETURN <magic(4)> <subprotocol_id(1)> <tx_type(1)> <aux(≤74 bytes)>
```

- `subprotocol_id = 0` for administration
- `tx_type` identifies the action (e.g., `10` = StrataAdminMultisigUpdate)

### SPS-51 — Witness Envelope

```
OP_FALSE OP_IF <520-byte chunks of SSZ-serialized SignedPayload> OP_ENDIF
```

- Max payload ~395KB
- Contains: `{ seqno, action, signatures }`

### SPS-65 — Administration Subprotocol

**What signers sign:** the ASM defines a canonical, human-readable message for each action (`SigningMessage::for_action`). It names the action, its parameters, the sequence number and the network. Signers sign it with Bitcoin `signMessage`. The format for each action is in [Verifying What You Sign](./verifying-what-you-sign.md).

**ASM verification flow:**
1. `payload.seqno > authority.last_seqno` (replay protection)
2. `payload.seqno ≤ authority.last_seqno + max_seqno_gap` (gap limit, default 10)
3. Verify threshold signatures against the current signer set
4. Queue update with `activation_height = current_height + confirmation_depth` (~2016 blocks)

## Offline Survivability

The backend is a convenience layer, not a requirement. If the backend is unavailable:

1. Signers can construct proposals manually
2. Collect signatures via out-of-band channels (copy/paste)
3. Build the Bitcoin transaction locally
4. Broadcast directly to the Bitcoin network

The ASM processes Bitcoin blocks regardless of how the transaction was constructed.

## Technology Stack

| Layer | Stack |
|-------|-------|
| Backend | Rust, Axum, PostgreSQL |
| Desktop Shell | Tauri 2, Rust |
| Frontend | React 18, TypeScript, Vite, TailwindCSS |
| Signing | secp256k1 `signMessage` (BIP-137) over the ASM signing message; SSZ-encoded `MultisigAction` |
| Hardware Wallet | Trezor, Ledger (HID interface) |
| Protocol | SPS-50/51/65, SSZ serialization |

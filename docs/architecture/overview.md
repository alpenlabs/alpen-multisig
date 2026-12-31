# Architecture Overview

This document defines the baseline architecture for the Strata Multisig application. It serves as the reference for all implementation decisions going forward.

### Documentation SSOT

| Topic | SSOT | Do not use for current architecture |
|-------|------|-------------------------------------|
| System design | This document + [`adrs/`](./adrs/) | [`archive/poc-specs/`](../archive/poc-specs/) (historical POC) |
| Accepted decisions | [`adrs/`](./adrs/) | [`2-discovery/`](../2-discovery/) notes, dated assessments |

Full internal map and conflict rules: [`docs/README.md`](../README.md).

## System Context

Strata Multisig is a desktop application that enables authorized signers to manage on-chain governance of the Strata bridge and Alpen rollup. The system coordinates signature collection off-chain, constructs Bitcoin transactions embedding governance payloads (SPS-50/51/65), and broadcasts them for the ASM (Administration State Machine) to process deterministically.

```
┌──────────────────────────────────────────────────────────────────────┐
│                         Desktop App (Tauri)                          │
│                                                                      │
│  ┌───────────────────────┐  Tauri IPC  ┌──────────────────────────┐  │
│  │  React Frontend (UI)  │────────────>│  Tauri Rust Shell        │  │
│  │  - Proposal mgmt      │  invoke()   │  - Signing library       │  │
│  │  - Signature collect. │             │  - Local ASM bundles     │  │
│  │  - Wallet connect     │             │  - HW wallet adapters     │  │
│  └───────────────────────┘             └─────────┬────────────────┘  │
│                                                   │                   │
│   Key material stays in Rust/device boundary;      │ HTTP (reqwest)    │
│   React receives only non-secret response fields    │                   │
└───────────────────────────────────────────────────┼──────────────────┘
                                                    │
                                                    ▼
                                     ┌──────────────────────────┐
                                     │   Orchestrator Backend   │
                                     │   Axum, Postgres/memory  │
                                     │   - Role sign-in         │
                                     │   - Bundle storage/sync  │
                                     └──────────────────────────┘

                  Desktop broadcasts directly to Bitcoin
                                                    ▼
┌──────────────────────────────────────────────────────────────────────┐
│                           Bitcoin (L1)                                │
│   OP_RETURN (SPS-50) + Witness Envelope (SPS-51)                     │
│   ┌────────────────────────────────────────────────────────────────┐ │
│   │ Strata Node → ASM (Administration State Machine)               │ │
│   │   - Parses admin txs from Bitcoin blocks                       │ │
│   │   - Verifies threshold signatures (SPS-65)                     │ │
│   │   - Manages queued updates + confirmation depth                │ │
│   │   - Enacts governance changes deterministically                │ │
│   └────────────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────────┘

Hardware Wallet integration — partially implemented (Trezor PoC)
  - Taproot-style account discovery flow via Tauri commands (m/86'/0'/73'/0/n)
  - Device address listing and on-device address verification
  - SPS-65 signing via synthetic tx binding PoC path
  - Ledger path remains documented but not wired to UI flows yet
```

## Governance Model — Five Authorities

Each ASM role has its own signer set, threshold and sequence number. The Strata Administrator authorizes Security Council rotations. Payout signers come from `signers.toml`.

| Authority | Role | Key Actions |
|-----------|------|-------------|
| **Alpen Admin** | Rollup governance | Verification keys, admin signer set updates |
| **Strata Admin** | Bridge governance | Safe harbor, verification keys, signer sets, security council, operators, bridge params |
| **Sequencer Manager** | Sequencer ops | Sequencer key rotation |
| **Security Council** | Emergency response | Defcon 1/3 emergency actions |
| **Payout Admin** | Payout operations | `block_payout` transaction construction and broadcast |

## Component Architecture

### 1. Orchestrator Backend (`orchestrator-be`)

For [ASM admin bundles](../specs/asm-admin-local-database.md), the coordinator provides role-scoped
sign-in, storage and sync. It reads the ASM for signer lists. Only the ASM decides protocol validity.
It also looks up how past bundles ended, with its own ASM node and Electrum.

- `GET /api/v1/health` and `GET /api/v1/ready` respond without checking dependencies.
- `POST /api/v1/auth/challenge`, `/verify` and `/logout` under the same auth prefix manage bearer sessions.
- `GET /api/v1/asm-admin/bundles` lists the session role's bundles. `POST` checks and merges one bundle.
- `GET /api/v1/asm-admin/outcomes` returns how the session role's past bundles ended. The app shows it only if its own
  ASM node gives no outcome, and marks the status "unverified".
- `asm-admin-core` supplies file and signature checks to both parties. The coordinator uses the status rules only to look up outcomes.
- [Payout admin](../specs/payout-admin-local-database.md) has separate routes and storage.

### 2. Desktop App (`desktop-app`)

**Tauri Shell** (`src-tauri/`): Rust process managing IPC commands, signing operations, and system-level operations.

```
desktop-app/src-tauri/src/
├── lib.rs               # Library crate: exposes domain + application + infrastructure + signing
├── main.rs              # Tauri binary: registers commands, manages AppState
├── commands/
│   ├── asm_admin.rs         # Local bundles, sync and sends
│   ├── hw_wallet.rs         # Device connection and signing
│   └── signing.rs           # compute_sighash/render_signing_message
├── domain/
│   ├── authority.rs         # Authority enum (wire (de)serialization), AuthorityParseError
│   └── action.rs            # Action, MultisigUpdate, CompressedPubKey, PubKeyError
├── application/
│   ├── orchestrator_client.rs  # OrchestratorClient trait + request DTOs + OrchestratorError
│   ├── asm_admin.rs         # In-memory bundles, observations, sync and sends
│   ├── tx_broadcaster.rs    # TxBroadcaster port (commit+reveal pair and single tx) + fallback walk
│   └── wallet_transactions.rs  # Unconfirmed sends and ordinary wallet fee bumps
└── infrastructure/
    ├── action_codec.rs      # Domain Action ⇄ Strata MultisigAction SSZ codec
    ├── signing.rs           # compute_sighash/sign_sighash/verify_threshold
    ├── orchestrator_client.rs  # HttpOrchestratorClient (reqwest impl of the trait)
    └── hw_wallet/           # Trezor + Ledger device protocols (PSBT signing, address verify), HwPsbtSigner seam
```

The app stores ASM bundles in memory and checks the connected wallet's role against the latest ASM state.
It signs and sends locally. The coordinator receives no send reports.

[ASM commands](../../desktop-app/src-tauri/src/commands/asm_admin.rs) pass sequence numbers as decimal strings.
The app renders the same message for review and signing.

**React Frontend** (`src/`): UI layer for all signer interactions.

```
desktop-app/src/
├── main.tsx             # React mount
├── App.tsx              # Root routes (wallet connect + signing PoC screens)
├── types/index.ts       # Shared frontend API result type
├── api/
│   ├── tauri-bridge.ts  # Generic Tauri IPC wrapper → ApiResult<T>
│   └── signing.ts       # Signing helpers mapped to Tauri commands
├── components/
│   └── HwWalletConnect.tsx
├── contexts/
│   ├── wallet-session-context.ts
│   └── wallet-session-provider.tsx
├── hooks/
│   └── use-wallet-session.ts
├── screens/
│   ├── wallet-connect-screen.tsx
│   ├── sign-poc-screen.tsx
│   └── screen-shell.tsx
└── wallet/              # Wallet adapter abstractions + Trezor/Ledger/Mock/Mnemonic PoC adapters
```

**Required Navigation Flow:**

```
Wallet Connect → Address Select → Authority Select → Dashboard
```

**Key Frontend Constraints:**
- Never expose private keys in UI state, logs, or storage
- Authority labeling required on every action form
- Quorum progress (`collected / required`) always visible for pending actions
- Exchange complete ASM bundles offline
- Deterministic payload summary before hardware wallet signing prompt
- Explicit fee inputs for broadcast (0.1 sat/vB increments, max 10,000 sat/vB)

### 3. E2E Tests (`e2e-tests`)

Workspace member crate, using the root `rust-toolchain.toml` (nightly).

**`e2e_asm_admin`** — Four ASM flows with two apps, a regtest node and an ASM worker: propose to Enacted,
cancel, offline exchange and outcomes from the coordinator. Each runs with the coordinator in memory and on Postgres. See the
[test README](../../e2e-tests/README.md).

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

`SigningMessage::for_action` binds the action, sequence number and network. The app and coordinator
use the same digest to check signatures.

**ASM verification flow:**
1. `payload.seqno > authority.last_seqno` (replay protection)
2. `payload.seqno ≤ authority.last_seqno + max_seqno_gap` (gap limit, default 10)
3. Verify ECDSA threshold signatures against current signer set
4. Consume the number. Apply immediate actions or queue delayed updates at the configured depth.

## Offline Survivability

Offline ASM work skips coordinator sign-in and sync. Signers exchange bundle files and send directly
from the desktop. The app still needs an ASM connection.

## Tech Stack Summary

| Layer | Stack |
|-------|-------|
| Backend | Rust, Axum 0.7, Tokio, Postgres (production via `DATABASE_URL`) or in-memory (local dev), `serde`, `tracing`, `tower-http` |
| Desktop Shell | Tauri 2, Rust, reqwest 0.12 (backend proxy), `strata-asm-txs-admin`, `strata-crypto` |
| Frontend | React 18, TypeScript 5, Vite 5, TailwindCSS 3, react-router-dom 6, `@tauri-apps/api`, ESLint 9, Prettier 3 |
| Signing | ECDSA (secp256k1 0.29.1), SSZ-encoded `MultisigAction`, SPS-65 signing message |
| HW Wallet | Trezor and Ledger via Rust-native adapters (Tauri commands) |
| Protocol | SPS-50/51/65, SSZ serialization, `strata-asm-txs-admin`, `strata-l1-txfmt` |
| E2E Tests | Rust nightly, pinned Alpen/Strata crates (with test-utils features) |
| CI | GitHub Actions: 2 parallel jobs (Rust lint/build/test, frontend lint/format/build). See [ADR-004](adrs/004-ci-pipeline-strategy.md) |

## Current State

> **Client-facing snapshot:** [`docs/external/architecture-overview.md`](../external/architecture-overview.md)

**Implemented (high level):**
- **Orchestrator** — Role sign-in and bundle sync with Postgres or in-memory storage.
- **Desktop** — Local ASM status, signing and commit/reveal broadcast. The Admin Wallet funds commits.
- **Signing:** SPS-65 sighash, threshold verification, HW wallet adapters (Trezor/Ledger).
- **CI / release:** GitHub Actions (ADR-004), signed releases, Tier-1 reproducible builds.

**Open / deferred (see specs and [`deferred-backlog.md`](../assessment/deferred-backlog.md)):**
- Payout Administrator full product line (partial `block_payout` coverage).
- Shared Send UX unifying wallet Send and governance broadcast (Phase 9).

## Capability status (where to look)

| Area | Document |
|------|----------|
| Admin Wallet / PRD §4 | [`admin-wallet-prd-compliance.md`](../specs/admin-wallet-prd-compliance.md) |
| Integration test pass rates by authority | [`external/integration-test-report.md`](../external/integration-test-report.md) |
| Upstream Alpen crate gaps | [`2-discovery/08-alpen-crate-prd-coverage.md`](../2-discovery/08-alpen-crate-prd-coverage.md) |
| Deferred user stories & NFRs | [`assessment/deferred-backlog.md`](../assessment/deferred-backlog.md) |

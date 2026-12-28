> **Outdated** — Coordinator responsibilities and ASM proposal status. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Protocol Research and Integration Assessment

This document provides a comprehensive technical assessment of the Strata Multisig system, covering protocol integration, hardware wallet compatibility, and system architecture.

## 1. Alpen Protocol Integration Assessment

The Alpen/Strata ecosystem publishes its protocol types as Rust crates that define the canonical SSZ encoding, signing message, and transaction format required by the onchain State Machine (ASM). This application pins them at `alpenlabs/asm` `v0.5.0-rc.1` (see [Alpen Protocol Dependencies and Upgrades](./alpen-protocol-dependencies.md)).

The central constraint of this integration is **SSZ serialization compatibility**. The canonical wire format for `MultisigAction`, `SignedPayload`, and all admin transaction types must match, byte-for-byte, what the ASM onchain subprotocol expects. A single discriminant, field-ordering, or signing-message difference produces a transaction the ASM will reject.

### 1.1 Core Protocol Crates

The system depends on a set of non-replaceable Alpen protocol crates:

- `strata-asm-txs-admin` (published as `strata-asm-proto-admin-txs`) — action model (`MultisigAction`, `UpdateAction`) and the signing message
- `strata-asm-admin-threshold-sig`, `strata-crypto` — signature validation and threshold logic
- `strata-asm-params` — role definitions and ASM parameters
- `strata-l1-txfmt`, `strata-l1-envelope-fmt` — SPS-50 header and SPS-51 envelope
- `ssz` — serialization layer

These crates are tightly coupled to the protocol and must match upstream byte-for-byte.

### 1.2 Implemented Update Types

Actions are `MultisigAction` values: either `Update(UpdateAction)` or `Cancel`. The application builds, signs, broadcasts and tracks to enactment these variants:

| `UpdateAction` variant | Update type | Authority |
|------------------------|-------------|-----------|
| `StrataAdminMultisig` | Strata Administrator signer update | Strata Admin |
| `OlStfVk` | Strata verification key update | Strata Admin |
| `OperatorSet` | Operator update | Strata Admin |
| `StrataSecurityCouncilMultisig` | Security Council signer update | Strata Admin |
| `SafeHarborAddress` | Safe Harbor address update | Strata Admin |
| `StrataSeqManagerMultisig` | Sequencer Manager signer update | Sequencer Manager |
| `Sequencer` | Sequencer update | Sequencer Manager |
| `AlpenAdminMultisig` | Alpen Administrator signer update | Alpen Admin |
| `EeStfVk` | Alpen Administrator VK update | Alpen Admin |
| `Defcon` | Defcon 1 and Defcon 3 | Security Council |

`Cancel` consumes a sequence number and removes a queued update of the same authority.

Whether an update is queued or applies at once comes from its confirmation depth in the ASM parameters. Updates with depth 0, such as Sequencer Manager updates and Defcon 1, apply in the block the reveal is mined and cannot be canceled.

`AsmStfVk` is deliberately not supported: the codec rejects it.

### 1.3 Outside the governance update flow

> Outdated: since the payout admin local database, the coordinator only signs payout admins in, stores block payouts bundles and the Past list; the desktop app broadcasts at quorum. See [the payout admin local database spec](../specs/payout-admin-local-database.md).

**Withdrawn:**
- Soft bridge update and hard bridge update — no longer relevant concepts; they have no counterpart upstream at any revision.

**Separate from SPS-65:**
- Admin Block Payout spends the bridge's payout connectors. The desktop checks the false-claim report and signs the block payouts transaction with Ledger wallet policies. The coordinator loads `signers.toml`, combines signatures and broadcasts at quorum.

### 1.4 Coverage Summary

| Authority | Supported Update Types |
|-----------|------------------------|
| Strata Sequencer Manager | 2/2 |
| Strata Administrator | 5/5 (signer, VK, operator, Security Council signer, Safe Harbor address) |
| Alpen Administrator | 2/2 (signer, VK update) |
| Security Council | 2/2 (Defcon 1; Defcon 3, with its cancel) |
| Admin Block Payout | Bitcoin payout connector spend |

## 2. Hardware Wallet Compatibility

Hardware wallet integration supports the required signing operations for the multisig system.

### 2.1 Required Capabilities

| Capability | Protocol Requirement |
|------------|---------------------|
| Admin ID key | BIP-84 P2WPKH at `m/84'/0'/73'/0/0` (`m/84'/1'/73'/0/0` on a Ledger off mainnet) |
| Admin Wallet key | BIP-86 Taproot account at `m/86'/0'/73'` (`m/86'/1'/73'` on a Ledger off mainnet), for fee funding |
| Message signing | Bitcoin `signMessage` (BIP-137), recoverable 65-byte signatures |
| On-device payload display | Signer must review the action before signing |

### 2.2 Signing Format

Signers sign the ASM's canonical, human-readable signing message for the action (`SigningMessage::for_action(action, seqno, network)`) with standard Bitcoin message signing. The message names the action, its parameters, the sequence number and the network (`Network:` line), and lists signers by their bech32 address. Trezor shows the text. Ledger can show the text or its SHA-256 hash. Signatures are checked against the signer's P2WPKH Admin ID.

The exact format per action is in [Verifying What You Sign](./verifying-what-you-sign.md).

### 2.3 Supported Devices

Trezor (Model T, Safe 3 and Safe 7, with Safe 5 expected to work) and Ledger (Nano S Plus, Nano X), with these capabilities:
- Bitcoin message signing with on-device display
- Taproot (BIP-86) input signing for the Admin Wallet
- USB communication with the desktop app

See the [Hardware Wallet Matrix](./hardware-wallet-matrix.md).

## 3. System Architecture

The system has three tiers: an **onchain layer** (Bitcoin + Strata ASM) that owns canonical governance state, an **offchain coordination layer** (orchestrator backend) that manages the pre-broadcast lifecycle, and a **client layer** (desktop app + hardware wallets) where signers interact and produce signatures.

The key architectural invariant is that the backend is a coordination service, not an authority. It collects signatures and tracks proposal status, but it cannot enforce protocol validity — that is the ASM's job. Backend downtime must not prevent signers from acting: the offline fallback path (manual aggregation plus direct broadcast) is a specification requirement.

### 3.1 System Components

```mermaid
flowchart LR

    subgraph ONCHAIN["Onchain Layer"]
        BTC["Bitcoin L1<br/>Settlement • Broadcast • Finality"]
        STRATA["Strata Node (ASM)<br/>Canonical governance state"]
        STRATA -->|"Reads chain / derives state"| BTC
    end

    subgraph OFFCHAIN["Offchain Coordination"]
        ORCH["Orchestrator Backend<br/>Proposals • Signatures • Lifecycle"]
        ORCH -->|"RPC / state sync"| STRATA
        ORCH -->|"Read-only RPC"| BTC
    end

    subgraph CLIENT["Client Layer"]
        subgraph DESKTOP["Desktop Application"]
            UI["React UI"]
            CORE["Tauri / Rust Core<br/>Signing message • Encoding • Device I/O<br/>Tx building • Signing • Broadcast"]
            UI <--> CORE
        end

        HW["Hardware Wallets<br/>Ledger • Trezor"]
        CORE -->|"USB"| HW
    end

    ELECTRUM["Electrum server<br/>Fee wallet sync"]

    CORE -->|"HTTP API"| ORCH
    CORE -->|"Bitcoin RPC / raw tx broadcast"| BTC
    CORE -->|"ASM RPC / read state"| STRATA
    CORE -->|"Electrum protocol"| ELECTRUM

    classDef onchain fill:#fef3c7,stroke:#f59e0b,stroke-width:2px,color:#92400e;
    classDef infra fill:#e0f2fe,stroke:#0284c7,stroke-width:2px,color:#075985;
    classDef client fill:#ecfdf5,stroke:#10b981,stroke-width:2px,color:#065f46;
    classDef wallet fill:#f3e8ff,stroke:#9333ea,stroke-width:2px,color:#6b21a8;

    class BTC onchain;
    class STRATA,ORCH,ELECTRUM infra;
    class UI,CORE client;
    class HW wallet;

    style DESKTOP fill:#f0fdf4,stroke:#10b981,stroke-width:2px,stroke-dasharray: 5 5;
```

**Component Responsibilities:**

| Component | Responsibilities | Owns |
|-----------|-----------------|------|
| **Bitcoin Network** | Final settlement. Validates and confirms admin transactions. | Finality |
| **Strata Node (ASM)** | Executes the admin subprotocol STF. Canonical source for signer sets, enacted actions, and sequence numbers. | Protocol validity |
| **Orchestrator Backend** | Proposal creation, signature collection, lifecycle tracking, authority-scoped access control. Reads signer sets and thresholds from the ASM. | Offchain coordination |
| **Tauri / Rust Core** | Signing message and transaction construction, device communication (USB), orchestrator client, session token, Admin Wallet sync over Electrum, broadcast over Bitcoin RPC. Security boundary between UI and signing operations. | Signing integrity |
| **React UI** | Signer-facing flows: wallet connect → authority select → sign-in → dashboard. Displays quorum progress, action details, lifecycle status. | User interaction |
| **Hardware Wallets** | Key storage and signing. On-device display of the signing message before signing. Private keys never leave the device. | Key custody |
| **Electrum server** | Indexes the chain so the desktop can sync the Admin Wallet that pays broadcast fees. | Fee wallet data |

### 3.2 Data Model

The orchestrator backend does not own protocol state. It coordinates around it. The canonical source of truth is always the onchain ASM (signer sets, enacted actions, sequence numbers).

**Governance State** (read from the onchain ASM, cached locally):

```
Authority
├── role: Authority            (strata_admin | sequencer_manager |
│                               alpen_admin | security_council)
├── signer_set                 P2WPKH signer programs (bech32 Admin IDs)
├── threshold: NonZero<u8>
└── last_seqno: u64            last sequence number confirmed onchain
```

**Coordination State** (owned by the backend):

```
Proposal
├── action_id: ActionId        sha256(seq_no_be ‖ action_hex_bytes),
│                              deterministic and idempotent
├── seq_no: u64
├── authority: Authority
├── status: ProposalStatus
├── required_signatures: u16   threshold read from the ASM at creation
├── action_hex: String         Serialized MultisigAction, hex-encoded
├── signatures: Vec<ProposalSignature>
├── broadcast_status: BroadcastStatus
├── commit_txid, reveal_txid   the commit/reveal pair currently tracked
└── broadcast_attempts         every pair registered by any signer

ProposalSignature
├── signer_pubkey: String      signer compressed pubkey, hex-encoded
└── signature_hex: String      Bitcoin message signature over the signing message

ProposalStatus  = Pending | Approved | Enacted | Canceled | Expired | Superseded
BroadcastStatus = Idle | CommitBroadcasted | CommitConfirmed
                | RevealBroadcasted | RevealConfirmed | Failed
```

The full field list is in the [API Reference](./api-reference.md#proposal-object).

**Design Principles:**

- The backend uses the ASM crates to decode `action_hex`, identify the authority, build the signing message and track enactment. It never defines protocol rules of its own.
- `ActionId` is content-addressed: `sha256(seq_no_be_bytes ‖ action_hex_bytes)`. The same `(MultisigAction, SeqNo)` pair always produces the same id, providing duplicate rejection and API idempotency.
- Sessions are bearer tokens. For governance, a signer signs a one-time challenge with their Admin ID key. The backend checks with the ASM that the key is in the authority's signer set and issues a token bound to that authority (24 hours by default). Later requests carry the token; they are not signed.

### 3.3 API Contract

The backend exposes a versioned HTTP API under `/api/v1`. It covers:

- health and readiness;
- sign-in;
- proposals;
- broadcast coordination;
- cancel proposals;
- Admin Block Payout sign-in and transaction coordination.

The full list is in the [API Reference](./api-reference.md).

**Authentication:** bearer token from a challenge signed with the signer's Admin ID key, bound to one authority (see above).

**Access Control:**
- **Authority scope.** The session's authority must match the proposal's authority.
- **Membership.** The signer's key must be in the ASM signer set for that authority. Membership is checked at sign-in and again for the signing key on every stored update, cancel or approval signature.
- **Visibility.** Reading another authority's proposal returns `404`, so its existence is not revealed.

### 3.4 Signing Message (SPS-65)

Each action is signed as a human-readable message built by the ASM crates (`SigningMessage::for_action(action, seqno, network)`), not as a raw tagged hash. Its contents are listed in [Signing Format](#22-signing-format). Each signer signs it with Bitcoin `signMessage`. The ASM verifies the threshold of signatures when processing the reveal.

### 3.5 Technology Stack

| Layer | Stack |
|-------|-------|
| Backend | Rust, Axum, PostgreSQL |
| Desktop shell | Tauri 2 |
| Frontend | React 18, TypeScript, TailwindCSS, Vite |
| Signing | `strata-asm-txs-admin`, `strata-asm-admin-threshold-sig`, `strata-crypto` |
| Hardware wallet | Trezor, Ledger (USB) |
| Bitcoin | `bitcoin` crate |

## 4. Protocol References

| Spec | Description |
|------|-------------|
| SPS-50 | Bitcoin transaction format — `OP_RETURN` header structure and magic bytes |
| SPS-51 | Witness envelope format — chunked payload inside `OP_FALSE OP_IF ... OP_ENDIF` |
| SPS-65 | Administration subprotocol — actions, signing message, threshold verification |

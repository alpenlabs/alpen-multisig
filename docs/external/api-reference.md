# API Reference

**Satisfies: PRD §3 (Backend requirements)** — Offchain coordination service

## Overview

The orchestrator (`orchestrator-be`) exposes a versioned HTTP API under `/api/v1` for offchain coordination of multisig proposals: proposal creation, signature collection, broadcast coordination and lifecycle tracking. It does **not** enforce protocol validity rules. The ASM is the authority on what is valid, and it verifies every signature at enactment.

The desktop app is the only client. Every endpoint except `/health`, `/ready` and the two sign-in calls needs a session token.

## Base URL

```
http://localhost:3000/api/v1
```

In production, the orchestrator runs behind a reverse proxy that terminates TLS (see the [Backend Deployment Guide](./backend-deployment-guide.md)).

## Conventions

- **Bodies** are JSON, with `snake_case` field names.
- **Hex** values (`action_hex`, `signature_hex`, txids, `action_id`) carry no `0x` prefix.
- **Timestamps** are Unix epoch **milliseconds** (integers), not ISO strings.
- **Authorities** are `snake_case` strings; see [Authority](#authority).

## Authentication

Sign-in proves that the caller holds a key in the authority's signer set, then issues a bearer token bound to that one authority.

1. `POST /auth/challenge` with the authority. The server returns a one-time challenge, valid for `AUTH_CHALLENGE_TTL_MS` (2 minutes by default).
2. The signer signs the challenge with their Admin ID key on the hardware wallet.
3. `POST /auth/verify` with the signature. The server checks it, checks with the ASM that the key is in the authority's current signer set, and returns a token valid for `AUTH_SESSION_TTL_MS` (24 hours by default).
4. Send the token on every other request:

```
Authorization: Bearer <token>
```

Sessions are kept in memory. A restart of the orchestrator signs everyone out. Signer-set membership is checked only at sign-in, not on each request.

A session sees only its own authority's proposals. Reading another authority's proposal returns `404`, so the response does not reveal that it exists. Writing to one returns `401`.

### Request a challenge

**POST** `/auth/challenge` — no session needed.

**Request body:**
```json
{
  "authority": "strata_admin"
}
```

**Response (200):**
```json
{
  "challenge_id": "9f2c…",
  "challenge_hex": "4b7a…",
  "challenge_message": "Strata Session Authentication v1 | Role: strata_admin | Challenge: 4b7a…",
  "issued_at_unix_ms": 1764849600000,
  "expires_at_unix_ms": 1764849720000
}
```

`challenge_message` is the line the hardware wallet displays and signs.

### Verify a challenge

**POST** `/auth/verify` — no session needed.

**Request body:**
```json
{
  "challenge_id": "9f2c…",
  "signer_pubkey": "03dd6d…",
  "signature_hex": "1f8a…",
  "signature_format": "bitcoin-message"
}
```

| Field | Type | Description |
|-------|------|-------------|
| `challenge_id` | string | From the challenge response. Each challenge can be used once. |
| `signer_pubkey` | string | Hex compressed public key of the signer's Admin ID |
| `signature_hex` | string | Hex signature |
| `signature_format` | string | `bitcoin-message` (`signMessage` over `challenge_message`, used by hardware wallets), `raw-ecdsa` or `p2wpkh-tx-binding` (ECDSA over `challenge_hex`) |

**Response (201):**
```json
{
  "token": "c41e…",
  "authority": "strata_admin",
  "signer_pubkey": "03dd6d…",
  "expires_at_unix_ms": 1764936000000
}
```

Any failure returns `401`: an unknown, used or expired challenge, a bad signature, an unknown format, or a key that is not in the signer set.

### Sign out

**POST** `/auth/logout` — ends the current session.

**Response:** `204 No Content`.

## Endpoints

| Method | Path | Purpose |
|--------|------|---------|
| GET | [`/health`](#health-check) | Liveness |
| GET | [`/ready`](#readiness-check) | Readiness (Bitcoin RPC) |
| POST | [`/auth/challenge`](#request-a-challenge) | Start sign-in |
| POST | [`/auth/verify`](#verify-a-challenge) | Finish sign-in, get a token |
| POST | [`/auth/logout`](#sign-out) | End the session |
| GET | [`/proposals`](#list-proposals) | List the authority's proposals |
| POST | [`/proposals`](#create-proposal) | Create a proposal with its first signature |
| GET | [`/proposals/next-seq-no`](#next-sequence-number) | Next free sequence number |
| GET | [`/proposals/:action_id`](#get-proposal) | One proposal, with its cancel proposal if any |
| POST | [`/proposals/:action_id/approve`](#approve-proposal) | Add a signature |
| PATCH | [`/proposals/:action_id`](#mark-proposal-approved) | Move `pending` → `approved` once quorum is reached |
| POST | [`/proposals/:action_id/broadcast/claim`](#claim-broadcast-slot) | Claim the broadcast before sending |
| PATCH | [`/proposals/:action_id/broadcast`](#report-broadcast-progress) | Report commit/reveal progress |
| GET | [`/proposals/:action_id/broadcast/attempts/check`](#check-an-additional-broadcast) | May this signer send their own pair? |
| POST | [`/proposals/:action_id/broadcast/attempts`](#register-an-additional-broadcast) | Register this signer's own commit/reveal pair |
| POST | [`/proposals/:action_id/cancel`](#create-cancel-proposal) | Create a cancel proposal for a queued update |
| GET | [`/proposals/:action_id/cancel-target-status`](#cancel-target-status) | Is a cancel's target still queued? |

### Health Check

**GET** `/health` — no session needed.

**Response (200):**
```json
{ "status": "ok" }
```

### Readiness Check

**GET** `/ready` — no session needed.

Returns `200` when the orchestrator can reach Bitcoin Core (it asks the node for a fee estimate). It does not check the ASM.

**Response (200):**
```json
{ "status": "ready" }
```

**Not ready:** `503` with an empty body.

### List Proposals

**GET** `/proposals`

Lists the session authority's proposals. Before answering, the server reconciles enactment with the ASM and expires overdue `pending` proposals, so the statuses returned are current.

**Query parameters:**

| Parameter | Type | Required | Description |
|-----------|------|----------|-------------|
| `status` | string | No | One of the [proposal statuses](#proposal-status) |

**Response (200):**
```json
{
  "proposals": [ { "…": "a Proposal object" } ]
}
```

See [Proposal object](#proposal-object).

### Create Proposal

**POST** `/proposals`

Creates a proposal for the session authority, with the creator's signature as the first one.

**Request body:**
```json
{
  "seq_no": 42,
  "action_hex": "0a1b…",
  "signer_pubkey": "03dd6d…",
  "signature_hex": "1f8a…",
  "title": "Rotate signer 3"
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `seq_no` | integer | Yes | Sequence number (u64); see [Next sequence number](#next-sequence-number) |
| `action_hex` | string | Yes | Hex SSZ-encoded `MultisigAction` |
| `signer_pubkey` | string | Yes | Must be the session's signer |
| `signature_hex` | string | Yes | The signer's signature over the action's signing message (see [Verifying What You Sign](./verifying-what-you-sign.md)) |
| `title` | string | No | Human label. Not signed and not part of `action_id`. |

The authority comes from the session, not the body. The action must belong to that authority. The required signature count is read from the ASM at creation.

**Response (201):** a [Proposal object](#proposal-object).

**Errors:**

| Status | When |
|--------|------|
| 400 | `action_hex` is not valid hex, does not decode as a `MultisigAction`, or is an action of another authority |
| 401 | `signer_pubkey` is not the session's signer |
| 409 | A proposal with the same `(seq_no, action)` exists; the message names its `action_id` so the caller can approve it instead |

### Next Sequence Number

**GET** `/proposals/next-seq-no`

**Response (200):**
```json
{ "next_seq_no": 43 }
```

The value is one past the higher of the authority's last sequence number on the ASM and the highest one stored by the orchestrator.

### Get Proposal

**GET** `/proposals/:action_id`

Returns one proposal. Before answering, the server reconciles it with the ASM and Bitcoin (enactment, confirmed reveal) and expires it if overdue.

**Response (200):** a [Proposal object](#proposal-object), plus:

| Field | Type | Description |
|-------|------|-------------|
| `cancel_proposal` | object or `null` | The cancel proposal targeting this one, as `{ action_id, status, signatures, required_signatures }` |

**Errors:** `404` if the proposal does not exist or belongs to another authority.

### Approve Proposal

**POST** `/proposals/:action_id/approve`

Adds a signature to a proposal.

**Request body:**
```json
{
  "signer_pubkey": "02ab…",
  "signature_hex": "2093…"
}
```

**Response (200):** the updated [Proposal object](#proposal-object). Reaching quorum does not change the status; the client then calls [Mark proposal approved](#mark-proposal-approved).

**Errors:**

| Status | When |
|--------|------|
| 401 | The proposal belongs to another authority |
| 404 | The proposal does not exist |
| 409 | This signer already signed |

> The orchestrator does not check this signature, and does not check that `signer_pubkey` is the session's signer. The ASM verifies every signature at enactment. See [Handoff § Security posture](./handoff.md#7-security-posture).

### Mark Proposal Approved

**PATCH** `/proposals/:action_id`

Moves a proposal from `pending` to `approved` once it has enough signatures. This is the only way to reach `approved`.

**Request body:**
```json
{ "proposal_status": "approved" }
```

**Response (200):** the updated [Proposal object](#proposal-object). Calling it on an `approved` proposal returns it unchanged.

**Errors:**

| Status | When |
|--------|------|
| 400 | `proposal_status` is anything but `approved` |
| 401 | The proposal belongs to another authority |
| 404 | The proposal does not exist |
| 409 | Not `pending`, quorum not reached, or `required_signatures` no longer matches the ASM's current threshold |

### Claim Broadcast Slot

**POST** `/proposals/:action_id/broadcast/claim`

Called by the desktop before it builds and signs the commit/reveal pair, so two signers do not send the same proposal at once. On success the proposal's `broadcast_status` becomes `commit_broadcasted`, with no txids yet.

A claim with no txids that is older than 10 minutes is treated as abandoned (`broadcast_claim_stale: true`) and can be claimed again.

**Response (200):** the updated [Proposal object](#proposal-object).

**Errors:**

| Status | When |
|--------|------|
| 401 | The proposal belongs to another authority |
| 404 | The proposal does not exist |
| 409 | Not `approved`; threshold changed on the ASM; the sequence number is already used on-chain; or another broadcast for this authority is in flight (`a broadcast for this authority is already in flight`) |

### Report Broadcast Progress

**PATCH** `/proposals/:action_id/broadcast`

The desktop reports what it did on Bitcoin. The orchestrator only records it; it never broadcasts.

**Request body:**
```json
{
  "broadcast_status": "reveal_broadcasted",
  "commit_txid": "5f1c…",
  "reveal_txid": "a93e…",
  "proposal_status": null,
  "broadcast_error": null
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `broadcast_status` | string | Yes | A [broadcast status](#broadcast-status) |
| `commit_txid`, `reveal_txid` | string | No | 64-character hex txids |
| `proposal_status` | string | No | `pending`, `enacted`, `canceled` or `expired`. `approved` is refused; use [Mark proposal approved](#mark-proposal-approved). `enacted` is accepted only after `reveal_confirmed` and once the ASM shows the change applied. |
| `broadcast_error` | string | No | Error text to show other signers |

When several commit/reveal pairs exist for the proposal, a `reveal_confirmed` report is checked against the Bitcoin node (which pair was mined first). A report about a pair the proposal no longer tracks changes nothing.

**Response (200):** the updated [Proposal object](#proposal-object).

**Errors:**

| Status | When |
|--------|------|
| 400 | Unknown `broadcast_status` or `proposal_status`, `proposal_status: approved`, or a malformed txid |
| 401 | The proposal belongs to another authority |
| 404 | The proposal does not exist |
| 409 | `enacted` requested before `reveal_confirmed`, or before the ASM shows enactment |

### Check an Additional Broadcast

**GET** `/proposals/:action_id/broadcast/attempts/check`

Asked before the device signs anything: may this signer send their own commit/reveal pair beside the one already in flight? Every pair carries the same signed action, so the ASM acts on whichever is mined first.

**Response (200):** the [Proposal object](#proposal-object) when the signer may proceed.

**Errors:** `409` with the reason, e.g. no pair in flight, the signer already sent a pair, or the signer reached the limit of 3 pairs per proposal. `401`/`404` as above.

### Register an Additional Broadcast

**POST** `/proposals/:action_id/broadcast/attempts`

Registers the signer's own pair before broadcasting it.

**Request body:**
```json
{
  "commit_txid": "5f1c…",
  "reveal_txid": "a93e…"
}
```

**Response (200):** the updated [Proposal object](#proposal-object); the pair is added to `broadcast_attempts`.

**Errors:** `400` for a malformed txid; `409` for the same reasons as the check, or when the pair is already listed. `401`/`404` as above.

### Create Cancel Proposal

**POST** `/proposals/:action_id/cancel`

Creates a proposal that cancels the queued update `:action_id`. The cancel is itself a proposal: it collects signatures and is broadcast like any other.

**Request body:**
```json
{
  "seq_no": 44,
  "action_hex": "0c2d…",
  "signer_pubkey": "03dd6d…",
  "signature_hex": "1f8a…"
}
```

The target must be `approved`, its reveal must be confirmed (`reveal_confirmed`), and its action must have a non-zero confirmation depth on the ASM. Actions that apply immediately (Sequencer Manager updates, Defcon 1) cannot be cancelled. If a cancel for the target already exists, it is returned instead of a new one.

**Response (200):** the cancel's [Proposal object](#proposal-object), with `target_action_id` set.

**Errors:**

| Status | When |
|--------|------|
| 400 | The target is not `approved`, its reveal is not confirmed, or it cannot be cancelled |
| 401 | `signer_pubkey` is not the session's signer, or the target belongs to another authority |
| 404 | The target does not exist |

### Cancel Target Status

**GET** `/proposals/:action_id/cancel-target-status`

`:action_id` is a **cancel** proposal. Checked before broadcasting it: if the target has already left `approved` (for example it was enacted), the ASM would reject the cancel.

**Response (200):**
```json
{ "target_queued": true }
```

**Errors:** `400` if `:action_id` is not a cancel proposal; `404` if it or its target does not exist or belongs to another authority.

## Data Types

### Proposal Object

Returned by every proposal endpoint.

```json
{
  "action_id": "e3b0c442…",
  "seq_no": 42,
  "authority": "strata_admin",
  "status": "approved",
  "required_signatures": 2,
  "action_hex": "0a1b…",
  "title": "Rotate signer 3",
  "signatures": [
    { "signer_pubkey": "03dd6d…", "signature_hex": "1f8a…" },
    { "signer_pubkey": "02ab…", "signature_hex": "2093…" }
  ],
  "broadcast_status": "reveal_confirmed",
  "commit_txid": "5f1c…",
  "reveal_txid": "a93e…",
  "broadcast_error": null,
  "target_action_id": null,
  "activation_height": 880123,
  "update_id_in_queue": 7,
  "created_at": 1764849600000,
  "updated_at": 1764853200000,
  "expires_at": 1765454400000,
  "broadcast_attempts": [
    {
      "broadcaster_pubkey": "03dd6d…",
      "commit_txid": "5f1c…",
      "reveal_txid": "a93e…",
      "created_at": 1764853100000
    }
  ],
  "is_cancelable": true,
  "broadcast_claim_stale": false
}
```

| Field | Description |
|-------|-------------|
| `action_id` | Deterministic id; see [Action ID](#action-id) |
| `seq_no` | Sequence number |
| `authority` | Owning [authority](#authority) |
| `status` | [Proposal status](#proposal-status) |
| `required_signatures` | Signatures needed, read from the ASM when the proposal was created |
| `action_hex` | Hex SSZ-encoded `MultisigAction` |
| `title` | Optional human label; `null` on older proposals |
| `signatures` | Collected signatures, in order |
| `broadcast_status` | [Broadcast status](#broadcast-status) |
| `commit_txid`, `reveal_txid` | The pair currently tracked: the latest registered, or the one mined |
| `broadcast_error` | Last error reported by a client, if any |
| `target_action_id` | Set on a cancel proposal: the proposal it cancels |
| `activation_height` | Block height at which a queued update applies; set once its reveal confirms |
| `update_id_in_queue` | The update's id in the ASM queue; needed to build a cancel |
| `created_at`, `updated_at` | Epoch milliseconds |
| `expires_at` | Epoch milliseconds; when a `pending` proposal expires (`created_at` + `PROPOSAL_EXPIRY_DAYS`) |
| `broadcast_attempts` | Every commit/reveal pair registered, oldest first |
| `is_cancelable` | Whether the action can ever be cancelled on-chain: `true` when its confirmation depth is non-zero. `false` for actions that apply immediately, for cancels themselves, and when the depth cannot be read from the ASM. |
| `broadcast_claim_stale` | `true` when a claim with no txids is older than 10 minutes, so Send is open again |

### Authority

| Value | Description |
|-------|-------------|
| `alpen_admin` | Alpen Administrator multisig |
| `strata_admin` | Strata Administrator multisig |
| `sequencer_manager` | Strata Sequencer Manager multisig |
| `security_council` | Strata Security Council multisig |
| `payout_admin` | Payout Administrator. Defined, but the ASM has no such role, so no proposal flow uses it. |

### Proposal Status

| Value | Description |
|-------|-------------|
| `pending` | Collecting signatures off-chain |
| `approved` | Quorum reached and marked approved by a client. It may not be broadcast yet; see `broadcast_status`. |
| `enacted` | The ASM applied the change. Not the same as the reveal confirming on Bitcoin. |
| `canceled` | A cancel proposal for it was enacted on the ASM, or a client reported it canceled |
| `expired` | Still `pending` when its window (`PROPOSAL_EXPIRY_DAYS`, 7 by default) ran out. Only `pending` proposals expire. |
| `superseded` | The authority's on-chain sequence number moved past this proposal's, so the ASM will refuse it. Terminal. |

For what each state means on screen, see [Proposal lifecycle states](./proposal-lifecycle-states.md).

### Broadcast Status

| Value | Description |
|-------|-------------|
| `idle` | Nothing sent |
| `commit_broadcasted` | Claimed, or commit sent |
| `commit_confirmed` | Commit mined |
| `reveal_broadcasted` | Reveal sent |
| `reveal_confirmed` | Reveal mined |
| `failed` | Sending failed; `broadcast_error` says why |

### Action ID

The `action_id` is a deterministic, content-addressed identifier:

```
action_id = hex(SHA256(seq_no_be_bytes ‖ action_bytes))
```

- `seq_no_be_bytes`: 8-byte big-endian sequence number
- `action_bytes`: the hex-decoded `action_hex`

The same `(seq_no, action)` always produces the same id, which is how duplicate proposals are rejected.

## Error Handling

Every error has the same body:

```json
{
  "error": "conflict: signer already signed",
  "errorCode": "conflict"
}
```

| `errorCode` | HTTP status | Meaning |
|-------------|-------------|---------|
| `unauthorized` | 401 | No or invalid session, or a write to another authority's proposal |
| `not_found` | 404 | The resource does not exist, or belongs to another authority (reads) |
| `bad_request` | 400 | Malformed input or an operation that is not possible |
| `conflict` | 409 | The state does not allow it (duplicate, quorum, claim in flight…) |
| `internal_error` | 500 | Unexpected error; the message is always `internal error` |

The `error` text explains the cause and is meant for people. Clients should branch on the HTTP status and `errorCode`.

## Rate Limiting

The API does not enforce rate limiting. Apply it at the reverse proxy.

## Cross-Origin Resource Sharing (CORS)

CORS allows any origin, any header, and the methods `GET`, `POST`, `PUT`, `PATCH` and `DELETE`. It is not configurable. The desktop app calls the API from its Rust layer, not from a browser, so restrict origins at the reverse proxy if the API is exposed publicly.

## Related Documents

- [Architecture Overview](./architecture-overview.md) — System design and component boundaries
- [Proposal lifecycle states](./proposal-lifecycle-states.md) — What each state means in the app
- [Backend Deployment Guide](./backend-deployment-guide.md) — Deployment and configuration
- [Verifying What You Sign](./verifying-what-you-sign.md) — The signing message format

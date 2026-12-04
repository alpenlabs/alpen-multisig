# Proposal lifecycle states

Requested in [#432](https://github.com/wakeuplabs-io/alpen-multisig/issues/432) so state changes can
be reviewed against expectations.

A proposal carries **two** independent states. `status` is where the proposal sits in its lifecycle;
`broadcastStatus` tracks the commit+reveal bundle on Bitcoin and only matters while `status` is
`approved`.

## `status` — lifecycle

| State | Definition | Set by |
|---|---|---|
| `pending` | Collecting signatures offchain. | Creation. |
| `approved` | Quorum reached; the bundle can now be broadcast. | A signer marking it approved (`PATCH /proposals/:id`), accepted once signatures ≥ threshold and the on-chain threshold snapshot is still current. |
| `enacted` | The ASM applied the change. **Not** the same as the reveal being confirmed on Bitcoin. | Backend, after the activation delay. |
| `canceled` | A cancel proposal for it was enacted on the ASM during the queue window. Reaching quorum on the cancel is not enough. | Backend, reconciling against the ASM; the desktop can also report it. |
| `expired` | Still `pending` when `PROPOSAL_EXPIRY_DAYS` (7 by default) ran out. Only pending proposals expire. | Backend, on read. |
| `superseded` | The authority's on-chain sequence number moved past this proposal's, so the ASM will refuse its transaction. Terminal, whether or not it was broadcast. | Backend, reconciling against the ASM. |

A cancel is itself a proposal and goes through the same states. It ends `enacted` when the ASM applies
it, or `expired` if its target was enacted first.

## `broadcastStatus` — the commit+reveal bundle

Only meaningful while `status` is `approved`. The app records what it sent and what it has seen
confirm; it does not re-check the mempool afterwards.

| State | Label in the app | Definition | Send button |
|---|---|---|---|
| `idle` | — | Nothing sent yet. | **Send** |
| `commit_broadcasted` | Commit sent | The commit transaction was broadcast. The app has not seen it confirm. | hidden (see below) |
| `commit_confirmed` | Commit confirmed | The commit transaction is mined. The reveal transaction goes out next. | hidden |
| `reveal_broadcasted` | Reveal sent | The reveal transaction was broadcast. The app has not seen it confirm. | hidden |
| `reveal_confirmed` | Reveal confirmed — awaiting ASM enactment | Both transactions are on chain. Nothing left to send: the ASM applies the change if it accepts the action. | hidden |
| `failed` | Send failed | The bundle was not broadcast, or it dropped out of the network. Either way it can be sent again. | **Retry send** |

### Exceptions to the Send button

- **Abandoned claim.** A `commit_broadcasted` claim with no stored transaction, older than the
  backend's reclaim window (10 minutes, `broadcastClaimStale`), is shown as **Send failed** with
  **Retry send**. Inside the window the claimer may still be at the device, so it stays in flight.
- **Additional pair.** While a pair is in flight (`commit_broadcasted` with a reveal txid,
  `commit_confirmed` or `reveal_broadcasted`), a signer with no pair of their own sees **Send your own
  commit + reveal**. Every pair carries the same signed payload, and the ASM acts on whichever reveal
  is mined first ([#605](https://github.com/wakeuplabs-io/alpen-multisig/issues/605)).

## `superseded` in the app

The app explains a superseded proposal in one of three ways:

- **Before confirmation.** Another action used the sequence number first. Create and sign a replacement.
- **After confirmation.** The transaction was mined but the ASM did not apply it. The fees were spent.
  Create and sign a replacement.
- **Frozen safe harbor.** A safe harbor rotation mined after the harbor was activated. The ASM accepted
  it and changed nothing. A replacement would be discarded the same way while the harbor is up.

# Spec: ASM admin local database

**Roles** — Alpen Administrator, Strata Administrator, Strata Sequencer Manager and Strata Security Council.

**Sources** — [PRD 06](../0-prd/06-prd-hardware-signer-and-block-payouts-update.md), [backend PRD](../0-prd/02-multisig-backend.md), [shared rules](../../asm-admin-core/src/), [desktop](../../desktop-app/src-tauri/src/application/asm_admin/), [coordinator](../../orchestrator-be/src/asm_admin/).

## Local database

**Export unsynced bundles before closing the app.** Disconnecting keeps the database. Quitting discards
every bundle, observation, upload and record of a send. Sign in again to sync or import saved files.

- Each role has its own bundles on the loaded network. The app checks the connected wallet's key against
  the current ASM signer list. A coordinator session never supplies the signing key.
- Offline skips sign-in and sync. Admins exchange whole bundles to combine signatures. The app still needs
  the ASM for checks and the usual Bitcoin connections for sends. Already listed bundles remain exportable
  if the ASM becomes unreachable.
- Bundle files are unencrypted. Anyone with a copy can read the action and use the signatures.

## Bundle file

Export, import and sync use one JSON object.
This example is a Defcon 3 update with no signatures yet.

```json
{
  "type": "strata-asm-proposal-bundle",
  "version": 1,
  "network": "signet",
  "createdAtUnixSeconds": 1766300000,
  "seqNo": 42,
  "actionHex": "010a",
  "signatures": []
}
```

All fields are required. The sequence number and Unix time are unsigned 64-bit integers.
The action is canonical SSZ in hex. Each signature has only `signerPubkey` (33-byte
compressed key) and `signatureHex` (64-byte compact ECDSA), both hex without a prefix. Missing, repeated
or extra fields invalidate the file. The file carries no ID, role, threshold, status or transaction IDs.

- The signed message covers network, sequence number and action. The action determines the role, including
  for a cancel, which embeds its target. The Strata Administrator signs a Council rotation and its cancel.
- Import, download and upload use the same check. A missing signer list prevents the check. Bad signatures,
  malformed keys and keys outside the role are left out. Import reports omitted and duplicate keys with reasons.
  A bundle with no signatures is still valid.
- The ID is SHA-256 of the eight big-endian sequence number bytes followed by the action bytes.
  Copies on the same network merge by signer. For two valid signatures by one key, the smaller in byte order wins.
  The receiver caps incoming creation time at its clock and keeps the later of the two times.

## Status of a bundle

Each refresh uses a single read of the latest ASM state, the local clock and the previous successful observation of each bundle.
An ASM read failure leaves observations unchanged. Status uses neither Bitcoin lookups nor old ASM states,
even on a node that keeps them. A number is used if it is at or below the role's last used number, including gaps.

1. **Unused.** At seven days from creation the bundle is Expired. Until then it is Approved if current
   signatures meet the current threshold and Pending otherwise. Sending changes none of these rules.
2. **Used and queued.** The bundle is Awaiting enactment. The app takes the first matching action and
   remembers its update ID and activation height, even after it leaves. Further matches require that ID too.
3. **Used and absent from the queue.** The bundle is over. The first applicable rule decides the outcome.
   - Already over at first sight gives Outcome unknown.
   - A queued update that disappeared before activation is Canceled, even across a gap in observations.
   - Heights more than one block apart give Outcome unknown.
   - A previously queued update is Enacted unless the effect is readable and absent, which gives Superseded.
   - An update with a waiting time that went straight from unused to over is Superseded.
   - An immediate action is Enacted if its effect is visible, Superseded if absent and Outcome unknown if unreadable.
4. Every outcome, including Outcome unknown, stays while the bundle is over. Only the remembered queue entry
   can reopen it while the number stays used. If a reorganization makes the number unused, the rule starts over.

The app checks the affected signers and threshold, active operators, sequencer key, active or pending OL
verification key, safe harbor address or activation, as appropriate. A frozen address can give Superseded.
ASM and EE verification keys and any effect already visible before the change are unreadable.

A cancel is immediate. Its effect is visible only if the exact target disappeared before activation.
If the target stayed queued or reached activation, the cancel had no effect. If the previous observation
lacked the target, the effect is unreadable.

## Create, sign and cancel

- The suggested sequence number is one above the highest of the role's last used number and the numbers
  of held Pending or Approved bundles with a current signature. Expired and unsigned bundles reserve nothing.
- Create, cancel and send require an unused number within `max_seqno_gap` of the last used number.
  A manually supplied number can overlap another bundle. Import and sync accept any number.
- A current signer can sign a Pending or Approved bundle once. A cancel has its own number, ID and signatures.
  Preparation and creation require a target Awaiting enactment and refuse a second Pending or Approved cancel
  with a current signature. Sending rechecks the target's ID and action against the queue.
- The app links the target to the lowest-numbered matching cancel that is not over, otherwise the highest
  numbered match. The embedded action identifies the target even without the original bundle.

## Coordinator and sync

The coordinator is untrusted. It checks ASM membership at sign-in and checks signatures on upload.
It computes no ASM status and receives no send reports. One database serves one network.

- Authenticated `GET /api/v1/asm-admin/bundles` returns every stored bundle of the session role.
  `POST` takes one JSON bundle and returns the merged copy. Another role's bundle gives 404.
  Storage holds only ID, role and file text in memory or Postgres. There is no cleanup or per-role quota.
- If a coordinator request is running, then local work does not wait for it. The app shows local bundles
  as soon as the ASM answers. It reads the ASM under the lock on local data, so a slow ASM can still delay work.
- Online, the app syncs in the background when a role opens, on navigation, after local changes and every
  15 seconds. Only one pass runs at a time. If local work requests another pass during sync, then the app
  starts one more pass when sync ends. Timer ticks do not queue passes.
- Sign-in waits for a running pass before it queues all held bundles of the role. Creation, signing and
  import queue local changes. Each pass checks and merges downloads independently, then uploads outstanding
  bundles with current signatures only. Before merging a download or an upload reply, the app reads the ASM
  again under the lock. One read covers the whole download. If the wallet key changes or the read fails,
  then the app stops the pass, reports a sync error and leaves outstanding uploads queued.
- A checked copy covers a bundle if its timestamp is at least as recent and it includes a valid signature
  from each current signer who signed, regardless of signature bytes. A covering copy or a final refusal
  (HTTP 400, 409, 413, 415 or 422) clears the sent work. If the app adds a signature during upload and
  the answer does not cover it, then the app keeps the signature and queues the bundle for the next pass.
- A timeout, connection failure or HTTP 401 ends the pass. After another error, such as HTTP 500, the app
  still tries the other uploads. If the reply lacks a signature for a signer in the upload, then the app
  reports a refusal and keeps the upload queued. An older timestamp alone leaves it queued without a warning
  because the coordinator's clock may be behind. A damaged row that fails to parse gives 500.
- The entire download and upload pass has 30 seconds. At the deadline the app keeps completed merges and
  upload results, leaves outstanding work queued and reports a `failed` sync error. When a pass ends, the
  app shows any sync errors and refusals and reads local bundles again. Local refreshes leave those messages
  in place until the next pass ends. Sign in again for `signed_out`.
- On startup the coordinator updates existing databases automatically. It deletes all old ASM proposals,
  their signatures and their send records, including transaction IDs. It keeps block payouts data in the current
  format. See the [runbook](../operations/runbook.md) before updating, especially for databases created by
  an earlier build of PR #37.

## Send and fees

Any current signer can send an Approved bundle. The app checks the number, quorum and preview again
before funding. The commit pays 1,500 sats plus the reveal fee to a one-time address. The reveal spends
that output and returns 1,500 sats to the wallet. Both fees round up to whole sats. A changed preview
requires another review.

The app submits the signed pair through Electrum with Bitcoin RPC fallback. Only the sending app remembers
the transaction IDs for each attempt. If delivery fails or is uncertain after signing both transactions,
the error includes both raw transactions. The app keeps the error and both transactions with the bundle
in memory, even after leaving Send or disconnecting. Reopen the proposal or cancel to find **Send manually**.
[Save both transactions before quitting the app](../operations/runbook.md#incidents). There is no automatic reveal retry.

## Invariants

1. If a file is imported or uploaded, then it has exactly the required fields, type, version and receiver network
   (`BundleFile::from_json`, `check_incoming`).
2. If two bundles have the same number and action bytes on one network, then they share an ID and merge by
   signature union (`Bundle::id`, `Bundle::merge`, `Bundle::insert`).
3. If a signature is admitted, then it verifies for the message and key and the key belongs to the action's
   current signing role (`check_incoming`, `verify`).
4. If the app reports a status, then it comes from the bundle, ASM, local clock and this run's observations
   (`LocalDatabase::refresh`, `LocalDatabase::merge`, `status::observe`).
5. If the outcome is Enacted, Canceled or Superseded, then the app observed the change at heights at most
   one block apart or saw the update leave early (`Observation::outcome`, `visibility::change`).
6. If the app exports a bundle, then it writes only the file fields (`AsmAdminState::export_bundle`, `Bundle::to_file`).
7. If data comes from the coordinator, then the app keeps only independently checked and merged bundles
   (`LocalDatabase::download`, `LocalDatabase::reply`, `Refresh::check`, `LocalDatabase::merge`).
8. If the app holds a bundle of the signed-in role and network, then it queues it for upload until covered
   or finally refused (`AsmAdminState::signed_in`, `LocalDatabase::merge`, `AsmAdminState::synchronize`, `Refresh::covers`).
9. If two uploads overlap, then storage keeps both sets of admitted signers
   (`Database::save` locks before reading and calls `merge`, which uses `Bundle::merge_into_stored`).
10. If an upload is valid for the session, then the coordinator accepts it in any order
    (`asm_admin::receive`, `check_incoming`, `Bundle::merge_into_stored`).
11. If the app builds a pair, then each fee uses the requested rate and actual virtual size and the commit
    carries no replace signal (`commit_funding::build_pair`, `check_pair`, `FeeRate::fee_sats`).
12. If the app restarts, then no bundle, send or status survives (`AsmAdminState::new` starts with an empty store).
13. If delivery of a signed pair fails or is uncertain, then the app keeps the error and both raw transactions
    with the bundle until exit and shows them only in the sending app (`AsmAdminState::submit`, `OwnSends`).

## Accepted shortcomings

- If the ASM is unreachable when a role opens, the app lists no bundles, so none can be exported until the ASM answers.
- Most Past bundles first seen after sign-in, restart or late import have Outcome unknown. Two blocks between refreshes
  can obscure the outcome even while the app runs. Another app may have seen the change. Record outcomes separately
  and check current ASM values where readable. A lagging or dishonest ASM node can give stale or false results.
- An unreadable queued change can show Enacted even if the ASM failed to apply it. An immediate change can be
  impossible to establish. Superseded cannot distinguish a competing action from an ASM refusal or prove fees
  were spent. The queue identifies neither the sender nor the transaction.
- Identical actions can follow the same queue entry, even for an unsent bundle. Two cancels can both show
  Enacted. Two changes to the same value activating together can leave the first Superseded.
  A reorganization that replaces a queue ID while the number stays used cannot reopen the old bundle.
- A signer rotation can return Approved to Pending. The coordinator retains previously accepted signatures.
  An app ignores departed keys for counts and uploads and skips them on import, so copies can differ.
- Creation time is unsigned. Merging a later time can extend expiry and clocks can disagree. Expiry stops
  signing and sending in the app. Existing signatures can still be used on chain.
- Coordinate numbers and sends with other admins. Different bundles can use the same number. Once the ASM uses it,
  the other action needs a new number and signatures. Other admins see no send in progress. Without a lock,
  two admins can send the same bundle, or one admin can send it twice after restart. Both pairs can cost fees
  even though only one can take effect.
- After restart the wallet cannot link a commit to a bundle. If the commit confirms and the reveal is lost,
  the one-time key is gone and the entire commit output may be lost. To raise the fee, send a new pair.
  That may require another confirmed coin while the first is tied up. Both pairs may confirm.
- Until the first sync ends, the app may omit other admins' proposals and suggest a sequence number that
  another pending proposal already uses.
- With 15-second polling, changes from other admins can take 15 seconds to arrive even on a healthy
  connection. The coordinator can delay, hide or lose bundles. A signer can upload unlimited valid bundles.
  Keep independent copies. A memory-only coordinator loses everything on restart.

## Differences from the PRD

- PRD 06 §3 requires a signed nonce for access. Offline mode checks wallet membership without sign-in.
- §4 requires a fee bump for every unconfirmed Admin Wallet send. Commits have none. Ordinary sends retain it.
- §5.2–3 count an update with quorum as Pending until Bitcoin confirms it. The app calls it Approved
  at quorum and Awaiting enactment in the queue. Even Sequencer Manager updates wait if the ASM
  assigns a nonzero depth.
- Approval and cancellation signatures travel in whole bundles. Raw transactions are available on a failed
  send only. There is no separate export before broadcast.
- The seven days run from the merged creation time while the number is unused, even for a sent bundle.
  A late confirmation can change Expired when the ASM processes the reveal.
- §5.4 limits Past to enacted, canceled and expired updates. Past also includes Superseded and Outcome unknown.
  Expired and canceled bundles survive restart only through sync or saved files. A file cannot restore the outcome.
- Backend PRD §3 requires the coordinator to run the ASM and enforce current membership. The coordinator
  reads the ASM via RPC. A removed signer can still list and upload bundles with an existing token
  until logout or expiry. New signatures require current membership.
- Backend PRD §4 calls for rejecting duplicate creation. Repeated uploads merge into one bundle.

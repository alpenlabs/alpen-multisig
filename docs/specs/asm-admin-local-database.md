# ASM admin local database

This contract covers the Strata Administrator, Strata Sequencer Manager, Alpen Administrator and Strata Security Council.
The shared rules live in `asm-admin-core`. The app, coordinator and screens implement the boundaries below.
See [PRD 06, section 5](../0-prd/06-prd-hardware-signer-and-block-payouts-update.md) and
[the backend PRD](../0-prd/02-multisig-backend.md).

## Bundle file

One JSON object travels unchanged in shape through file export, paste, import, download and upload.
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

Every field is required. Each signature has exactly two fields, for example
`{"signerPubkey":"0279…1798","signatureHex":"30a4…cc02"}`. Long hex values in examples are shortened.
Keys are compressed (33 bytes), signatures compact ECDSA (64 bytes), and the action is SSZ-encoded
`MultisigAction`. Hex has no prefix. Export uses lowercase. Network uses Bitcoin's `Network` JSON encoding
as in payout. Creation time and sequence number are unsigned 64-bit JSON integers. Creation time is in Unix seconds.
The file carries no ID, title, authority, threshold, status, queue information or TXIDs.
A change to what the ASM receives on chain requires a new file version.

### Check and merge

1. Read the original JSON with `BundleFile::from_json`. Reject missing, repeated, unknown or mistyped
   fields, bare signature lists and old proposal exports. Preserve duplicate-field detection
   when reading HTTP responses. For a list, parse the raw JSON of each element independently.
2. Run `check_incoming(file, network, now, authorities)` on every import, download, POST and POST response.
   It checks type, version, receiver network, hex and canonical SSZ, then uses `MultisigAction::required_role`.
   A cancel embeds the targeted update. The Strata Administrator signs a Council rotation and its cancel.
   Missing ASM signers for a role are a read error. An absent signer list cannot be treated as an empty list.
3. Check each key against that role's current P2WPKH signer list and each signature against the key and
   `SigningMessage::for_action(action, seq_no, network)`. Report each omitted key and reason in `Checked::left_out`.
   A malformed hex string, failed verification, signer outside the role or duplicate signer omits one signature.
   Keep the bundle even when no signature survives. A missing field in a signature object invalidates the file.
4. `Bundle::id` recomputes the existing action ID, lowercase hex SHA-256 of the eight big-endian sequence
   number bytes followed by the action bytes. The example ID is
   `816848de8648a4040fb65c5481065057abee0596ba3b3ba6c28625e7468bf682`. Scope storage by network.
5. Cap incoming creation time at the receiver's clock. `Bundle::merge` requires identical network, sequence number
   and action. Keep the later creation time and one signature per key, taking the smaller signature in byte order
   on a tie. The result is independent of merge order. For an already checked coordinator row,
   `Bundle::merge_into_stored` preserves the original admission decision across signer rotations and clock changes.
   It returns a file. Every receiving app checks the file afresh.

## Status of a bundle

Read `strata_asm_getStatus` once per refresh. Pass its result to `state::decode_anchor` and
`AsmState::from_anchor`. Height is the last processed L1 height. Read the role configurations, last used numbers,
maximum gap, waiting times, queue, bridge and checkpoint facts from this anchor. If the read fails, report the
error and retain the previous observations. No Bitcoin tip, transaction lookup or historical ASM read participates.

For each held bundle, call `status::observe(previous, bundle, state, now)` and keep the returned `Observation`
in memory. Read `Observation::status()`. The previous observation is the last successful refresh for this bundle.
A number is used if it is at or below the signing role's last used number, including skipped numbers.

1. Unused number. At seven days (604800 seconds) since creation the status is Expired. Otherwise count distinct
   current signers with `Bundle::current_signatures`. At or above today's threshold the status is Approved,
   otherwise Pending. For an Approved Defcon 1 show “Quorum reached”.
2. Used number and matching queued update. Show Awaiting enactment. On first matching the action,
   `AsmState::queued` takes the first equal action and `Observation::update` remembers its update ID and
   activation height. From then on both ID and action must match. Keep both values after the entry leaves.
   A cancel never enters the queue.
3. Used number and no matching queued update. The bundle is over. Apply the first matching rule.
   - If already over on the previous refresh, keep the previous answer, including Outcome unknown.
   - If first seen over, show Outcome unknown.
   - If previously queued and still below its remembered activation height, show Canceled, even across a jump.
   - If the two heights are more than one block apart, show Outcome unknown.
   - If previously queued, show Enacted unless the change is readable and absent, in which case show Superseded.
   - If previously unused and the action has a nonzero waiting time, show Superseded. Another action may have
     consumed the number or the ASM may have refused the update.
   - Otherwise the action is immediate. Show Enacted for a visible change, Superseded for a readable but absent
     change and Outcome unknown for a change that cannot be read.
4. A used number that becomes unused again clears the remembered entry and restarts the rule. While the
   number stays used, only the same action with the remembered ID can reopen an over bundle. Without a
   remembered ID no queue entry can reopen it.

`visibility::change` answers “cannot be read” for every change already visible on the previous refresh.
An immediate action in that case gives Outcome unknown. Observing an update leave the queue at its
activation height still gives Enacted when the change cannot be read.

- Multisig updates require the target's new threshold, added signers present and removed signers absent.
  For a Council rotation this reads the Council.
- OL verification keys match the active or a pending checkpoint predicate by type and condition.
  ASM and EE verification keys cannot be read. The sequencer key must match.
- Use only active operators (`is_in_current_multisig`). Every added key must be active and none of the
  removed indices can be active. Indices are never reused. This also covers removal-only updates.
- A safe harbor address must match the installed descriptor, so a frozen address can give Superseded.
  Defcon 1 and 3 need active safe harbor.

A cancel takes effect immediately. If its exact target (ID and embedded action) was unseen in the previous queue,
the change cannot be read. Otherwise it is visible only if the target disappeared before activation. A still queued
target or a height at or beyond activation means the change is absent. In the activation block the ASM processes
the target first.

### Accepted shortcomings

- Before the app has seen an update ID, a never-sent bundle can follow a queued twin with the same action.
- A reorganization that replaces an update ID while the number stays used cannot reopen the old bundle.
- Two cancels of one target can both show Enacted.
- Two updates of the same value activating in one block can leave the first at Superseded.

### New sequence number

`status::next_seq_no` takes one plus the highest of the role's last used number and its held Pending and
Approved numbers on the loaded network **with at least one current signer's signature**. Expired and
unsigned bundles release their numbers. Refuse exhaustion of `u64` or a result above the gap.

Use `status::check_seq_no` for create, cancel and send, including previews. The number must be above the
signing role's last used number and at most `max_seqno_gap` above it. A manually entered number held by
another bundle is allowed within that range. No number is reserved during review. Import and sync accept
every number, including used and competing numbers and numbers above the gap.

## Coordinator HTTP contract

`wire::BUNDLES` is `/api/v1/asm-admin/bundles`. Use the existing ASM challenge and response, and send
`Authorization: Bearer <token>`. A configured base URL ending in `/api/v1` already includes that prefix.
The coordinator reads the administration section for membership and upload checks (`decode_admin` and
`authorities`). It never computes the status of a bundle, polls Bitcoin or receives sends.

- GET with no body returns 200 and `wire::ListResponse`, a JSON array of all stored bundle objects for
  the session role, including old and unsigned bundles. An empty list is `[]`. Select by stored role
  and parse the stored text. The receiving app checks the signatures on download.
- POST with `Content-Type: application/json` takes `wire::UploadRequest`, one bundle object.
  Return 200 and `wire::UploadResponse`, the merged stored object, including on first upload or a repeat.
  No wrapper or separate signature endpoint. Omitted signatures alone never cause a refusal.
  Check before admitting. Under one lock covering insert and update, read the current row, merge and save.
  This includes two concurrent first uploads. In memory and Postgres store only ID, derived role and file text.
  Never delete a bundle. Use one network per coordinator database.
- Errors use the existing `{"error":"bad request: invalid actionHex","errorCode":"bad_request"}` shape.
  Use 400 `bad_request` for a permanently invalid file, 401 `unauthorized` for missing or expired credentials,
  404 `not_found` for a different role (same response as a missing item), 503 `unavailable` for unavailable ASM
  facts, and 500 `internal_error` for storage failures. Both routes return 500 if a stored file fails
  to parse. POST also returns 500 for a stored role mismatch or `StoredBundleError` from
  `merge_into_stored`. Reserve 400 for bad input.
  Return no other role's data in any response.
  A Council signer cannot see the Administrator's Council rotations through a Council session.

## App storage and sync

The app holds bundles, observations, the upload queue and its own sends in Rust memory only.
Disconnect keeps them. Exit discards them. Export anything that never reached the coordinator before exit.
Scope every lookup to the loaded network and selected authority. The signing role follows from the action,
never from a caller's assertion. Check the connected wallet's membership for the selected role, including offline.

Online and offline, use the connected wallet's key for the signer. Never take that key from the coordinator
session. Mount one `asm_admin_overview` poll above all screens of the open role. Refresh on entry, every
15 seconds (including on Create and Admin Wallet), and on every screen action, including after local changes.
Serialize refreshes so a slow response cannot replace newer observations. Each refresh uses one ASM read
for all checks, counts and observations. A failed ASM read rejects the refresh and leaves the prior view
intact. Show the ASM error. Session and coordinator failures always return the local view with `syncError`.

- Work offline skips sign-in and sync. The ASM and the normal send facilities are still used.
- Online, require the native session's authority and base URL to match before syncing. On sign-in enqueue
  all held bundles of that role and network. Enqueue on create, import and local signing.
  Download all, check each file independently and merge it into the local copy. Reject other roles and networks.
  After each merge, remove the bundle from the queue if the checked coordinator copy covers the merged bundle.
  Otherwise enqueue it. A copy covers a bundle if its creation time is at least as recent and it has a verified
  signature for every current signer who signed the bundle, even if the signature bytes differ.
- Upload each queued bundle of this role and network. Send only current signatures, so departed signers cannot
  prevent acknowledgment. Check and merge the response. Acknowledge only a copy of the same bundle that
  covers what was sent. Keep any new local signatures missing from the response queued. Only acknowledgment
  or a final refusal (HTTP 400, 409, 413, 415 or 422) removes the sent work. Every other failure stays queued, including
  401, 404, 500, timeouts, missing signatures and malformed acknowledgments. Retry on refresh.
  Stop sync for this refresh on a timeout, connection failure or HTTP 401, but continue other uploads
  after a bundle error such as HTTP 500.
- Report refusals for this call only. Only file import names omitted signers. Do not retain coordinator
  responses, warnings or observations about the coordinator.

## App commands for the screens

[TypeScript contract](../../desktop-app/src/types/asm-admin.ts). The examples give raw Tauri arguments,
resolved values and rejected values under `input`, `output` and `error`. These are alternatives in the examples.
Pass the contents of `input` directly to `invoke`. The existing `tauriCall` wrapper gives
`{"ok":true,"data":"42"}` or `{"ok":false,"error":"ASM unreachable"}`. Rust rejects with a string.
A failed broadcast carries JSON text inside that string.

Use `strata_admin`, `sequencer_manager`, `alpen_admin` or `security_council` for `authority` as in
`authorityFromRole`. Use decimal strings for sequence numbers in IPC, including the signing path.
Parse as `u64` in Rust. Never convert through a JavaScript number. Keep file JSON as text.
Timestamps in the new commands are Unix seconds. All hex in calls is unprefixed.

### Work offline, list, refresh and sync

At sign-in, **Work offline** enters the usual screens with the selected wallet and role. Call
`asm_admin_overview` with `baseUrl: null`. No session or additional command is needed. Online, pass
the configured API base URL after sign-in. Use the returned list for dashboard, detail, sign, cancel and
send screens. Look up by `bundleId`, including cancels. No separate detail request is needed.

```json
{
  "input": {"authority":"security_council","baseUrl":null},
  "output": {
    "asmHeight": 900100,
    "signers": ["tb1q…89","tb1q…32"],
    "bundles": [{
      "bundleId":"8168…f682","authority":"security_council","seqNo":"42",
      "actionHex":"010a","actionType":"defcon_3","title":"Proposal #42 - Defcon 3",
      "status":"awaiting_enactment","signedBy":["0279…1798","03ab…1234"],"threshold":2,
      "createdAtUnixSeconds":1766300000,"expiresAtUnixSeconds":1766904800,
      "activationHeight":900110,"updateIdInQueue":7,"isCancelable":true,
      "cancelBundleId":null,"target":null,"ownSends":[{"commitTxid":"aa…01","revealTxid":"bb…02"}]
    }],
    "syncError":null,"refused":[]
  },
  "error":"ASM unreachable"
}
```

An online refresh can succeed locally with sync problems.

```json
{
  "input":{"authority":"security_council","baseUrl":"https://coordinator.example/api/v1"},
  "output":{
    "asmHeight":900111,"signers":["tb1q…89","tb1q…32"],"bundles":[],
    "syncError":{"code":"failed","message":"Upload timed out"},
    "refused":[{"direction":"download","bundleId":null,"reason":"invalid actionHex"}]
  },
  "error":"ASM has no authority for Strata Security Council"
}
```

`asm_admin_overview` never rejects because of a session or coordinator error. A missing, expired or
rejected session gives `syncError` such as `{"code":"signed_out","message":"Sign in to sync"}`.
Offer sign-in while keeping the local view. Other sync errors use `failed`. Successful and offline reads
have null `syncError`. `refused` entries use `download` or `upload` and a nullable ID if the file could
not be decoded. There is no `leftOut` in this response.

- `signers` lists current Admin IDs in ASM order. `signedBy` lists the compressed public keys counted
  toward the current threshold. Use the existing Admin ID conversion to display signers and missing approvals.
  `ownSends` lists this app's successful pairs, oldest first, or `[]`. A send never changes the status of a bundle.
- Derive `title` from sequence number and action using the current fallback wording, including `Cancel #43`.
  Remove the free-text title, its input and “Last change”. Bundles have no change timestamp.
  Map self-rotations to `multisig_update`, Council rotations to `council_signer_update`, and all verification
  key updates to `vk_update`. The remaining values are `operator_set_update`, `sequencer_key_update`,
  `safe_harbor_address_update`, `defcon_1`, `defcon_3` and `cancel`.
- `activationHeight` and `updateIdInQueue` come from `Observation::update`. Both are null until observed
  and stay available after the update leaves the queue. Keep the existing “Changed nothing on chain” note.
  Show a countdown from `asmHeight` only while Awaiting enactment. `isCancelable` means a new cancel can
  be started under the rule below. `cancelBundleId` links the target to the chosen cancel or is null.
  Only a cancel has a non-null `target`, for example `{"updateId":7,"actionHex":"010a","queued":true}`.
  `queued` comes from `AsmState::queued_target`, which checks both ID and embedded action.
- For Superseded say “Another action used the sequence number, or the ASM did not apply the update.”
  Keep the existing specific text for a safe harbor address change while the harbor is active.
- Pending shows `pending`. Approved shows `approved` and `awaiting_enactment`. Past shows `expired`,
  `enacted`, `canceled`, `superseded` and `outcome_unknown`. For Outcome unknown explain that the app
  missed the change or could not read its effect. Use `expiresAtUnixSeconds` for the seven-day countdown.
  Every admin of this role can send an Approved bundle. No shared send progress or lock.

### Create and sign

Call `asm_admin_next_seq_no` before reviewing a new update. Show gap and exhaustion errors.
The admin can enter a number within the ASM range even if the suggested number is unavailable.

```json
{"input":{"authority":"security_council"},"output":"42","error":"sequence number 42 exceeds max_seqno_gap 10 above the last used number 31"}
```

Use the existing action builders and wallet signing flow below. After explicit confirmation,
`asm_admin_create` accepts the exact signed update, checks it, stamps it with the local clock and returns
its ID. Do not renumber signed actions. A locally produced signature must survive the shared check before
reporting success. This requirement also applies to signing and canceling.

```json
{
  "input":{"authority":"security_council","seqNo":"42","actionHex":"010a","signerPubkey":"0279…1798","signatureHex":"30a4…cc02"},
  "output":"8168…f682",
  "error":"signature does not verify"
}
```

`asm_admin_sign` adds a confirmed signature to a held update or cancel using its exact sequence number
and action. Offer signing to current signers who have not signed while Pending or Approved. Refresh after
signing and offer Send when quorum is reached.

```json
{
  "input":{"authority":"security_council","bundleId":"8168…f682","signerPubkey":"03ab…1234","signatureHex":"481b…7766"},
  "output":"8168…f682",
  "error":"This signer already signed the bundle"
}
```

### Import and export

On file drop, file selection or paste, send the complete text to `asm_admin_import_bundle`. Show the omitted
signers and reasons even when the file succeeded. If called on a detail screen, compare the returned ID
before navigating. An import can also introduce a new bundle.

```json
{
  "input":{"authority":"security_council","text":"{\"type\":\"strata-asm-proposal-bundle\",\"version\":1,\"network\":\"signet\",\"createdAtUnixSeconds\":1766300000,\"seqNo\":42,\"actionHex\":\"010a\",\"signatures\":[{\"signerPubkey\":\"ff\",\"signatureHex\":\"00\"}]}"},
  "output":{"bundleId":"8168…f682","leftOut":[{"bundleId":"8168…f682","signerPubkey":"ff","reason":"expected a compressed public key"}]},
  "error":"bundle network is regtest, expected signet"
}
```

For Save or Copy, `asm_admin_export_bundle` returns the exact JSON text for the existing file or
clipboard helper. Export remains available if sync or an ASM refresh fails.

```json
{
  "input":{"authority":"security_council","bundleId":"8168…f682"},
  "output":"{\"type\":\"strata-asm-proposal-bundle\",\"version\":1,\"network\":\"signet\",\"createdAtUnixSeconds\":1766300000,\"seqNo\":42,\"actionHex\":\"010a\",\"signatures\":[]}",
  "error":"Bundle not found"
}
```

### Cancel

For a target with a remembered update ID, Rust calls `status::matching_cancel` with all held candidates
and their current statuses. Match by network, update ID and embedded action. Choose the lowest sequence
number among matches that are not over. If all are over, choose the highest number. Return its ID in
`cancelBundleId` so screens can show that cancel's approval count without repeating the matching rule.

Both `asm_admin_prepare_cancel` and `asm_admin_cancel` require the target to be Awaiting enactment.
Call `matching_cancel` again with only Pending or Approved candidates that have a current signer's signature.
If any match, both commands refuse with the existing cancel's sequence number, for example
`"Cancel #43 already exists for this update"`. Apply the same guard to `isCancelable`. An unsigned
cancel alone cannot block a new one.

Use the target's bundle ID to prepare and create a cancel. Preparation returns the unsigned action for the
exact queue entry and the next sequence number. This replaces the old separate queue lookup and builder.

```json
{
  "input":{"authority":"security_council","bundleId":"8168…f682"},
  "output":{"seqNo":"43","actionHex":"0007000000080000000a"},
  "error":"Target is no longer queued"
}
```

After the wallet signs that action, call `asm_admin_cancel`. Recheck that the exact target is still queued
and matches the signed cancel. Return the new cancel bundle's ID. Use the **cancel's own bundle ID** for
detail, signing and sending. If the original bundle is missing, show the update decoded from the embedded
action. Recheck the target before sending a cancel.

```json
{
  "input":{"authority":"security_council","targetBundleId":"8168…f682","seqNo":"43","actionHex":"0007000000080000000a","signerPubkey":"0279…1798","signatureHex":"30a4…cc02"},
  "output":"b8bc…6142",
  "error":"Cancel does not match the queued update"
}
```

### Preview and send

Call `asm_admin_prepare_send` when opening Send and when the fee rate changes. The rate is integer sats
per 1,000 virtual bytes. Show both actual sizes and fees and the commit amount (1,500 sats plus reveal fee).
The commit has no replace signal. The fee code supplies both fees using the real transaction sizes.

```json
{
  "input":{"authority":"security_council","bundleId":"8168…f682","feeRateSatPerKvb":2000},
  "output":{"bundleId":"8168…f682","feeRateSatPerKvb":2000,"commitAddress":"tb1p…89","commitAmountSats":2100,"commitVbytes":153,"commitFeeSats":306,"revealVbytes":300,"revealFeeSats":600},
  "error":"Insufficient funds"
}
```

Only after explicit confirmation call `asm_admin_send` with the displayed preview. Rust must check Approved
again, use current signatures, and verify the preview against what will be funded. If the address, amount
or fees changed, require a fresh preview. On success show both TXIDs. Keep them only in `ownSends` in
this process. No automatic resend, recovery, fee bump or send report. Another send requires a new confirmation.

```json
{
  "input":{"authority":"security_council","preview":{"bundleId":"8168…f682","feeRateSatPerKvb":2000,"commitAddress":"tb1p…89","commitAmountSats":2100,"commitVbytes":153,"commitFeeSats":306,"revealVbytes":300,"revealFeeSats":600}},
  "output":{"commitTxid":"aa…01","revealTxid":"bb…02"},
  "error":"The preview changed. Review the new amounts before sending."
}
```

On broadcast failure after both transactions have been built, reject with JSON text, for example
`"{\"code\":\"broadcast_failed\",\"message\":\"Commit accepted. Reveal rejected.\",\"commitTxHex\":\"0200…01\",\"revealTxHex\":\"0200…02\"}"`.
Parse as `AsmBroadcastFailure`, show the error and offer both raw transactions to copy. Distinguish a known
rejection from uncertain delivery in the message. Do not retain the raw transactions after leaving this result.

### Existing commands used by these flows

Keep the existing wallet, Admin Wallet, node settings and fee controls. These examples specify the ASM
screen calls that remain alongside `AsmAdminCommands`. Each example has the command name, arguments
and resolved value. Failures reject with a string such as `"ASM unreachable"`, `"Invalid action"` or
`"Signature rejected"`. A canceled wallet prompt does not submit a bundle. No screen receives a bearer token.

When choosing a role, check membership. Only online, start the sign-in challenge, sign it with the existing
wallet adapter, complete it, and check the session on entry. Logout on disconnect. The existing sign-in
calls retain their nested `input` argument and snake_case response fields.

```json
[
  ["check_authority_memberships",{"pubkeyHex":"0279…1798"},{"strata_administrator":false,"strata_sequencer_manager":false,"alpen_administrator":false,"strata_security_council":true}],
  ["orchestrator_auth_start",{"input":{"baseUrl":"https://coordinator.example/api/v1","authority":"security_council"}},{"challenge_id":"abc","challenge_hex":"ab01","challenge_message":"…"}],
  ["orchestrator_auth_complete",{"input":{"baseUrl":"https://coordinator.example/api/v1","challengeId":"abc","signerPubkey":"0279…1798","signatureHex":"33…00","signatureFormat":"bitcoin-message"}},{"session_id":"123","authority":"security_council","signer_pubkey":"0279…1798","expires_at_unix_ms":1766303600000}],
  ["orchestrator_auth_get_session",{},{"session_id":"123","authority":"security_council","signer_pubkey":"0279…1798","expires_at_unix_ms":1766303600000}],
  ["orchestrator_auth_logout",{},null]
]
```

A missing session resolves to `null`. A session's `signer_pubkey` never supplies the wallet key.
On the role and action screens, keep reading current values for display
and convert compressed public keys for the approvals list. Separate display calls never feed `observe`.

```json
[
  ["get_multisig_config",{"authority":"security_council"},{"signers":["tb1q…89","tb1q…32"],"threshold":2}],
  ["get_current_vk",{},{"typeId":10,"typeName":"Bip340Schnorr","conditionHex":"11…11"}],
  ["get_current_operators",{},["79be…1798"]],
  ["get_safe_harbor_status",{},{"activated":false,"addressHex":"0479…1798","address":"tb1p…89"}],
  ["admin_ids_for_pubkeys",{"pubkeys":["0279…1798"]},{"0279…1798":"tb1q…89"}]
]
```

When a form is complete, build its action. On detail and review, decode the bytes. Keep the existing
`DecodedAction` variants and the raw-hex fallback. Council rotations name the target role in the form
and the authorizing role in the signing message.

```json
[
  ["build_admin_multisig_update_hex",{"input":{"role":"security_council","addKeys":["tb1q…89"],"removeKeys":[],"newThreshold":2}},{"actionHex":"0103…"}],
  ["build_vk_update_hex",{"input":{"authority":"alpen_admin","typeId":10,"conditionHex":"11…11"}},{"actionHex":"0108…"}],
  ["build_operator_set_update_hex",{"input":{"addOperatorKeys":["79be…1798"],"removeOperatorIndices":[1]}},{"actionHex":"0104…"}],
  ["build_sequencer_key_update_hex",{"input":{"newPubKey":"79be…1798"}},{"actionHex":"0105…"}],
  ["build_safe_harbor_address_update_hex",{"input":{"address":"tb1p…89"}},{"actionHex":"010b…"}],
  ["build_defcon_1_action_hex",{},{"actionHex":"0109"}],
  ["build_defcon_3_action_hex",{},{"actionHex":"010a"}],
  ["decode_action_hex",{"actionHex":"010a"},{"kind":"defcon_3"}],
  ["decode_action_hex",{"actionHex":"0007000000080000000a"},{"kind":"cancel","targetUpdateId":7,"targetActionHex":"010a"}]
]
```

Before signing, show the canonical message and compute its digest. Pass the same action and number to the
wallet adapter. The app and screens steps must carry decimal `seqno` strings through these IPC calls and the
adapter context to avoid rounding. The signing algorithm and device prompts stay unchanged. Local signing
inputs to create, sign and cancel may contain a 64-byte compact signature or the wallet's 65-byte compact
signature with trailing recovery ID. Rust checks the wallet result and strips the recovery byte before the
shared file check. Files only accept 64-byte signatures.

```json
[
  ["compute_sighash",{"seqno":"42","actionHex":"010a"},{"seqno":"42","sighashHex":"9a…88"}],
  ["render_signing_message",{"seqno":"42","actionHex":"010a"},"Strata ASM Administration v1\nNetwork: signet\nAction: Defcon 3\nAuthorized By: Strata Security Council\nSequence: 42"],
  ["hw_wallet_sign",{"vendor":"ledger","seqno":"42","actionHex":"010a","derivationPath":"m/84'/1'/0'/0/0"},{"publicKeyHex":"0279…1798","signatureHex":"30a4…cc0201"}]
]
```

The existing bridge reads dropped files and handles explicit Save and Copy requests. Pass the string
unchanged. For a failed broadcast, Copy takes the selected raw transaction instead.

```json
[
  ["read_dropped_json",{"path":"bundle.json"},"{…}"],
  ["save_json_file",{"content":"{…}","filename":"bundle.json"},null],
  ["write_clipboard",{"text":"{…}"},null]
]
```

## Invariants

1. If a file is imported or uploaded, then it has exactly the required fields, type, version and receiver network (`BundleFile::from_json`, `check_incoming`).
2. If two bundles have the same number and action bytes on this network, then they have the same ID and merge by signature union (`Bundle::id`, `Bundle::merge`).
3. If a signature is admitted, then it verifies for the signed message and key and the key is in the derived role's current signer list (`check_incoming`, `verify`).
4. If the app shows the status of a bundle, then it derived it from ASM facts, its clock and this run's observations (`observe`, app step).
5. If the app shows Enacted, Canceled or Superseded, then it observed the transition at most one block apart or saw the update leave early (`Observation::outcome`, `visibility::change`).
6. If the app exports a bundle, then it exports exactly the file fields (`Bundle::to_file`, app step).
7. If data comes from the coordinator, then the app stores only checked bundles merged into its own (`check_incoming`, `Bundle::merge`, app step).
8. If the app holds a bundle of the signed-in role on the loaded network, then it uploads it unless the checked coordinator copy already covers it (app step).
9. If two simultaneous uploads name the same bundle, then the stored row contains both sets of signatures (`Bundle::merge_into_stored` under one lock, coordinator step).
10. If an upload is valid for this session, then the coordinator accepts it regardless of order (`check_incoming`, `Bundle::merge`, `Bundle::merge_into_stored`, coordinator step).
11. If the app builds a commit and reveal, then both fees use the requested rate and actual transaction sizes and the commit carries no replace signal (app step, fee builder).
12. If the app restarts, then it holds no bundle, send or status from a previous run (app step).

## Differences from the PRD

Admins copy whole bundle files in place of bare signature lists. Commits cannot be fee-bumped. Past also
includes Superseded and Outcome unknown. After restart the app can recover expired and canceled files only
from imports or successful sync, and an already over bundle has Outcome unknown. Old coordinator databases
must be recreated for the fresh migration. Existing proposals are not converted. The ASM waiting time governs
queueing even for Sequencer Manager actions if the deployment uses a nonzero depth. Section 5.2 of PRD 06
assumes those actions never wait.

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
  "signatures": [],
  "sentReveals": []
}
```

Every field is required, including `sentReveals`. The sequence number and Unix time are unsigned 64-bit integers.
The action is canonical SSZ in hex. Each signature has only `signerPubkey` (33-byte
compressed key) and `signatureHex` (64-byte compact ECDSA), both hex without a prefix. Missing, repeated
or extra fields invalidate the file. The file carries no ID, role, threshold, status or transaction IDs.

- The signed message covers network, sequence number and action. The action determines the role, including
  for a cancel, which embeds its target. The Strata Administrator signs a Council rotation and its cancel.
- Import, download and upload use the same check. A missing signer list prevents the check. Bad signatures,
  malformed keys and keys outside the role are left out. Import reports omitted and duplicate keys with reasons.
  A bundle with no signatures is still valid.
- `sentReveals` contains signed Bitcoin transactions in hex, one per send. If a transaction fails to
  decode or its tag and first input's inscription script do not carry the bundle's action and sequence
  number, then the receiver omits it. Embedded signatures are never checked for quorum. The reveal names
  the commit in its input. There is no separate transaction ID, commit, child, key or sender field.
- If two copies merge, then keep every distinct reveal by bytes. Later signatures do not change a reveal.
  Anyone with a copy can broadcast a stored reveal even after expiry.
- The ID is SHA-256 of the eight big-endian sequence number bytes followed by the action bytes.
  Copies on the same network merge by signer. For two valid signatures by one key, the smaller in byte order wins.
  The receiver caps incoming creation time at its clock and keeps the later of the two times.

## Status of a bundle

Each refresh uses a single read of the latest ASM state, the local clock and the previous successful observation of each bundle.
An ASM read failure leaves observations unchanged. Status uses no Bitcoin transactions. If a bundle is over and its
outcome is not final, then the app reads [old ASM states](#old-states-and-final-outcomes). A status marked
"unverified" comes from the coordinator. Every other status comes only from the app's own ASM node.
A number is used if it is at or below the role's last used number, including gaps.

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
4. An outcome stays while the bundle is over. Only old ASM states can replace Outcome unknown or an outcome
   that is not final. Only the remembered queue entry can reopen a bundle while the number stays used.
   If a reorganization makes the number unused, the rule starts over.

The app checks the affected signers and threshold, active operators, sequencer key, active or pending OL
verification key, safe harbor address or activation, as appropriate. A frozen address can give Superseded.
ASM and EE verification keys and any effect already visible before the change are unreadable.

A cancel is immediate. Its effect is visible only if the exact target disappeared before activation.
If the target stayed queued or reached activation, the cancel had no effect. If the previous observation
lacked the target, the effect is unreadable.

### Old states and final outcomes

Enacted, Canceled and Superseded are outcomes. The block that decided an outcome is its first confirmation. An
outcome is final once a lookup has seen it with 6 confirmations. Until then the screens add for example
"final in 3 blocks", because a reorganization can still change it. The ASM follows every new block at once.

A restarted app has no previous observation, so a bundle that is already over starts with Outcome unknown.
After each read of the list the app looks up every bundle that is over and has no final outcome, online and offline,
once per newest ASM block. The app and the coordinator use the same code (`lookup::look_up_all`), each with its own nodes.

1. The Electrum server names the block of a height. The ASM node returns the state of that block
   (`strata_asm_getAnchorState`). If Electrum and the ASM have different newest blocks before or after the lookups,
   then the pass has no results.
2. If the newest state says that the number is unused or that the update is queued, then no old state is read.
3. A search by halving finds the first block in which the role's last used number reaches the bundle's number.
   That takes about 20 heights per bundle for 100,000 blocks, with two calls each.
4. The old states count only if the search found the states of two adjacent blocks, with the number unused in the
   first and used in the second. Without them a later identical action could pass for this one.
5. The rules above are applied to these two states, the two states around the activation of a queued update, the
   states of the last blocks one by one and the newest state. If none of them is
   missing, then the block of an outcome that is not final is exact.

If a missing or undecodable state leaves the outcome open, then the app keeps the status it shows. If the states are
there and show no outcome, then the status becomes Outcome unknown. If a call fails or returns the state of another block,
then the app tries again after the next read of the list. If the signer or the node configuration changes during a
lookup, then the app discards the results. Old states are kept only until the pass ends.

### Outcomes from the coordinator

The coordinator looks up outcomes with its own ASM node and [saves them](#coordinator-and-sync). A signed-in app reads
them at the end of each sync. If its own ASM node leaves the outcome unknown, then the app shows the coordinator's.
This also covers an Electrum server that does not answer, as in "Trusted endpoint" mode as long as there is no public one.

- Every screen that shows such an outcome says so, for example "Enacted, unverified, final in 3 blocks", in neutral
  colors and with a sentence that names the coordinator as the source. The app cannot detect a false outcome.
- The app keeps this outcome beside its own observation, which stays Outcome unknown. Sending, canceling, signing,
  uploads and the next number read only the own observation. The app counts the blocks with its own newest ASM state.
- The comparison of current and proposed values on the screens treats a proposal as enacted only if that is verified.
- If the call fails, then the app keeps the outcomes it has. An older coordinator answers 404 and has none.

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
It receives no send reports. The only status it computes is an outcome, which an app marks
["unverified"](#outcomes-from-the-coordinator). One database serves one network.

- Authenticated `GET /api/v1/asm-admin/bundles` returns every stored bundle of the session role.
  `POST` takes one JSON bundle and returns the merged copy. Another role's bundle gives 404.
  Storage holds only ID, role, file text and outcome in memory or Postgres. There is no cleanup or per-role quota.
- Every 30 seconds the coordinator reads the newest state of its own ASM node. Once per newest block it
  [looks up](#old-states-and-final-outcomes) every bundle without a final outcome and replaces or clears the saved one.
  So a reorganization of fewer than 6 blocks corrects itself. A final outcome is never looked up again.
  - If a call fails, then the coordinator keeps the saved outcome and tries again in 30 seconds.
  - If the ASM node is still below the block of a saved outcome, then the coordinator keeps the outcome.
- Authenticated `GET /api/v1/asm-admin/outcomes` returns the outcomes of the session role by bundle ID, each with
  `status`, `height` and `isFinal`.
- If a coordinator request is running, then local work does not wait for it. The app shows local bundles
  as soon as the ASM answers. Reads of the newest state run one at a time and never wait for a lookup. Signer selection can proceed during a
  network request. If the signer changes, then discard late results for the previous signer. Electrum
  checks run separately with a 30-second timeout.
- Online, the app syncs in the background when a role opens, on navigation, after local changes and every
  15 seconds. Only one pass runs at a time. If local work requests another pass during sync, then the app
  starts one more pass when sync ends. Timer ticks do not queue passes.
- Sign-in waits for a running pass before it queues all held bundles of the role. Creation, signing and
  import queue local changes. Each pass checks and merges downloads independently, then uploads outstanding
  bundles with current signatures only. Before merging a download or an upload reply, the app reads the ASM
  again. One read covers the whole download. If the wallet key changes or the read fails,
  then the app stops the pass, reports a sync error and leaves outstanding uploads queued.
- A checked copy covers a bundle if its timestamp is at least as recent and it includes a valid signature
  from each current signer who signed, regardless of signature bytes, and every stored reveal. A covering copy or a final refusal
  (HTTP 400, 409, 413, 415 or 422) clears the sent work. If the app adds a signature or reveal during upload and
  the answer does not cover it, then the app keeps the change and queues the bundle for the next pass.
- A timeout, connection failure or HTTP 401 ends the pass. After another error, such as HTTP 500, the app
  still tries the other uploads. If the reply lacks a reveal or a signature for an uploaded signer, then the app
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

Any current signer can send an Approved bundle. The app checks the number, quorum, cancel target and
confirmed preview. The preview shows the sum of all three fees. Every transaction is version 2 with
lock time zero. Taproot default signatures cover all inputs and outputs. Fees round up to whole sats.

1. The device signs the commit. The first output pays 330 sats plus the reveal's virtual size in sats
   to a one-time Taproot address. The second pays change to the Admin Wallet. The commit pays the
   chosen rate for its own size. Coin selection must leave standard change sufficient for the child.
2. The app signs the reveal with the [temporary key](admin-wallet-ephemeral-reveal-key.md) and forgets
   the key immediately. The reveal spends only output zero of the commit. Output zero is the zero-value
   tag and output one returns 330 sats to the Admin Wallet. The fee is always 1 sat/vB.
3. The device signs the child. It spends the reveal's 330 sats and the commit's change in that order.
   It returns one output to the Admin Wallet. Its fee is the chosen rate times the combined virtual size
   of reveal and child, less the reveal fee. The commit and reveal use input sequence `0xffffffff`.
   Every child input uses `0xfffffffd` to signal replacement.

Only after both device approvals does the app add the signed reveal to the bundle. Online it uploads
the bundle outside the local data lock and waits at most five seconds. If the coordinator does not
confirm the reveal, then broadcast still proceeds, the result asks the admin to save the bundle and
normal sync retries. Offline the admin must save the bundle after sending to recover the reveal later.

The app broadcasts commit, reveal and child in order, through Electrum with Bitcoin RPC fallback.
If the commit is refused, then stop and offer Send. If the reveal is refused for its fee, then submit
the reveal and child together to Bitcoin Core. A refused package allows both Send and Raise fee.
If the node explicitly refuses the commit or the package, then show all three signed transactions for
manual broadcast. If a commit or child was refused, then its coins stay locked until a successful
check no longer finds it, because another source may have accepted it without an answer. Send runs
that check first. If the refused child added coins, then the same check forgets the child, so that no retry
can cancel a payment. If another transaction of the wallet took the coins of a missing commit, then the
send is over. An already known or mined transaction counts as accepted. If a check fails after
the node refused a commit, then keep the refusal and never retry that commit automatically.

### Recovery and fee raises

Every 30 seconds the app syncs the Admin Wallet and looks for commits named by stored reveals that
spend coins of this wallet. If a reveal names a commit, then verify the spend before treating it as
this wallet's send. If the reveal is mined and the bundle is no longer Approved, then stop checking
that pair once no coins of a refused commit or child wait for a successful check. A preview checks only the selected bundle. If the wallet or Electrum is unavailable, then
the bundle explains why Send is unavailable.
Electrum history for the commit address shows whether the reveal is mined
(positive height), waiting (zero or negative height), or absent. A wallet transaction spending output
one of the reveal is the child. Each check records the time and the result for each transaction,
including refusal reasons. Other wallets see no attempt. Only the ASM determines the status of a bundle.

If the reveal is unmined and the bundle is Approved, then retry missing transactions that are available
and offer Raise fee on the bundle. After restart the app can recover a missing reveal from an imported
or synced bundle. A missing commit or child cannot be recovered from the bundle. If the commit is gone,
then send again. If only the child is gone, then create a new child with Raise fee. If a signer rotation
invalidated the inscription script and the ASM has processed the reveal's block but the bundle is still
Approved, then Send is available again.

A raise requires the sending wallet, a fresh preview and one device signature. It spends the old child's
inputs or, without that child, the reveal's 330 sats and any unspent commit change. Add confirmed coins
only as needed. The fee is the chosen rate times the virtual size of all unmined transactions including
the new child, less the fees of the unmined parents. The preview shows whether the raise adds coins.
If there is no old child, then the minimum is 1 sat/vB of the new child's size. If replacing a child,
then use the larger of the following two minimum fees in sats, with sizes in virtual bytes.

- `old fee + new size`
- `floor(old fee × new size / old size) + 1`

If the reveal is waiting, then broadcast only the new child. If the reveal is missing, then package it
with the new child. A raise leaves the bundle unchanged.

## Invariants

1. If a file is accepted on import or upload, then it has exactly the required fields including `sentReveals`, the expected type and version, and the receiver network
   (`BundleFile::from_json`, `check_incoming`).
2. If two bundles have the same number and action bytes on one network, then they share an ID and merge by
   signature union (`Bundle::id`, `Bundle::merge`, `Bundle::insert`).
3. If a signature is admitted, then it verifies for the message and key and the key belongs to the action's
   current signing role (`check_incoming`, `verify`).
4. If the app reports a status, then the app computed it from the bundle, ASM states, the local clock and this run's
   observations. The ASM states can include old ones. An "unverified" outcome is the only exception
   (`LocalDatabase::refresh`, `LocalDatabase::merge`, `status::observe`, `lookup::look_up`).
5. If the outcome is Enacted, Canceled or Superseded, then the app has two ASM states at most
   one block apart around the change or a state in which the update left early. If the outcome is "unverified", then
   the coordinator had them (`Observation::outcome`, `visibility::change`).
6. If the app exports a bundle, then it writes only the file fields (`AsmAdminState::export_bundle`, `Bundle::to_file`).
7. If data comes from the coordinator, then the app keeps only independently checked and merged bundles and, apart
   from them, "unverified" outcomes
   (`LocalDatabase::download`, `LocalDatabase::reply`, `Refresh::check`, `LocalDatabase::merge`, `AsmAdminState::synchronize`).
8. If the app holds a bundle of the signed-in role and network, then it queues it for upload until covered
   or finally refused (`AsmAdminState::signed_in`, `LocalDatabase::merge`, `AsmAdminState::synchronize`, `Refresh::covers`).
9. If two uploads overlap, then storage keeps both sets of admitted signers
   (`Database::save` locks before reading and calls `merge`, which uses `Bundle::merge_into_stored`).
10. If an upload is valid for the session, then the coordinator accepts it in any order
    (`asm_admin::receive`, `check_incoming`, `Bundle::merge_into_stored`).
11. If the app builds a send, then use version 2, lock time zero, default Taproot signatures and fixed output order. Only the child signals replacement.
12. If the app funds a commit, then pay the chosen rate, fund a 1 sat/vB reveal returning 330 sats and leave enough change for the child to pay the combined rate.
13. If the app signs the reveal, then forget the random temporary key immediately. Never derive it from a seed, log it or persist it.
14. If either device signature fails, then store and broadcast nothing. If both succeed, then save the reveal first and wait at most five seconds for online upload.
15. If a reveal enters a bundle, then check its action and number, merge by byte union and require it in sync acknowledgments. Never count its embedded signatures.
16. If the app restarts, then recover sends only from loaded bundles, the synced wallet and Electrum. If Electrum fails, then infer no absence and disable Send.
17. If the bundle is not Approved, then do not send, rebroadcast or raise. If the pair belongs to another wallet, then do not display, rebroadcast or raise it.
18. If a loaded pair is open, then lock the commit change, reveal coin and child output. Keep evicted commit inputs locked until refusal while Approved. If a commit or child was refused, then lock its inputs until a successful check no longer finds it. Never retry a refused child whose added coins are free. Release change if approval lapses and the child is gone.
19. If a bundle is loaded, then refuse ordinary fee bumps for all three transactions. If raising, then replace only the child and add only confirmed inputs. If replacing a child, then pay at least the old fee plus 1 sat/vB of the replacement and strictly increase the child's own fee rate.
20. If the commit is refused, then stop and preserve the refusal across failed checks. If fee policy rejects the reveal and a child is available, then package only the reveal and child.
21. If the app treats a stored reveal as a wallet send, then its first input spends output zero of a commit funded by this wallet, its control block and inscription script match that output's Taproot address, and its Schnorr signature verifies (`own_commit`).
22. If a status is shown without "unverified", then every ASM state behind it came from the app's own ASM node
    (`AsmAdminState::look_up_outcomes`, `Held::shown`).
23. If an outcome comes from the coordinator, then every screen that shows it says "unverified"
    (`Held::shown`, `proposalStatusStyle`).
24. If the app's own ASM node gives an outcome, then the app shows it and not the coordinator's (`Held::shown`).
25. If the newest ASM state says that a number is unused or an update is queued, then no old state changes that
    (`lookup::look_up`, `LocalDatabase::take_outcomes`).
26. If a status is "unverified", then it enables no action. Sending, canceling, the next number and uploads ignore it
    (`Held::observation`).
27. If Electrum and the ASM have different blocks at the newest ASM height, then a lookup has no results
    (`lookup::check_chain`).
28. If a call fails, then try again later. A failed call is not the same as a deleted state (`lookup::fetch_state_at`).
29. If a lookup is slow or hangs, then local work and the bundle list do not wait for it (`AsmAdminState::look_up_outcomes`).
30. If an outcome is final, then a lookup saw it with 6 confirmations. If it is not, then the app and the coordinator
    look it up again after each new block (`Observation::looked_up`, `Observation::needs_lookup`, `OutcomeJob::save_outcomes`).

The checks are in `commit_plan`, `check_pair`, `Parents::plan`, `Child::sign`, `AsmAdminState::submit`,
`Bundle::add_reveal`, `Refresh::covers_entries`, `check_pairs`, `PairLocks`, `build_rbf_psbt` and `OwnSend::deliver`.

## Accepted shortcomings

- If the ASM is unreachable when a role opens, the app lists no bundles, so none can be exported until the ASM answers.
- A bundle first seen after it is over keeps Outcome unknown if the ASM node deleted the states around the change
  or Electrum does not answer, and the coordinator has no outcome either. The same holds if two blocks
  pass between refreshes. Another app may have seen the change.
  Record outcomes separately and check current ASM values where readable.
- An "unverified" status rests on trust in the coordinator. A dishonest one can show any outcome for a used number,
  or none.
- The coordinator has no outcome for a bundle that it never accepted, or that arrived after its ASM node had deleted
  the old states. A memory-only coordinator loses its outcomes on restart and looks them up again.
- A reorganization of 6 or more blocks can leave a wrong final outcome, in the app until a restart and on the
  coordinator permanently. If the app's lookups fail, then it notices that a bundle is open or queued again,
  but not a change from one outcome to another. The number of blocks until final can then also be too high.
- The countdown uses heights only. If a reorganization comes together with the last confirmation, then the old outcome
  is shown without a countdown until the next lookup, usually for a few seconds.
- A lagging or dishonest ASM node can give stale or false results. The lookup also trusts Electrum to name the blocks of
  one chain. If the ASM node kept states of replaced blocks, then a dishonest Electrum server can mix them in.
- If one block holds two admin transactions of a role, then the outcome of either can be wrong.
- If the ASM node answers with an error for one old state each time, then that lookup is repeated after every read.
- An unreadable queued change can show Enacted even if the ASM failed to apply it. An immediate change can be
  impossible to establish. Superseded cannot distinguish a competing action from an ASM refusal or prove fees
  were spent. The queue identifies neither the sender nor the transaction.
- Identical proposals can get the wrong status. Two updates are identical if they make the same change with different
  sequence numbers. The ASM gives each its own queue ID, but the queue entry does not store the sequence number. The
  app and the coordinator therefore search the queue for the change and take the first match. If identical updates are
  in the queue at the same time, then they can all follow the same entry.
  - Example: number 7 has queue ID 3 and number 8 has queue ID 4. After a cancel of ID 3, both show Canceled, but
    ID 4 still takes effect. A restarted app finds ID 4 as long as it is queued, and can then cancel it.
  - The coordinator saves the wrong outcome, and never corrects it once it is final.
  - The same happens to an update that the ASM never accepted, if its number is used and an identical one is queued.
  - Before activation, check the queue of the ASM for a second entry with the same change. Each entry needs its own
    cancel.
- Two cancels of the same update can both show Enacted. Two changes to the same value activating together can leave the
  first Superseded. A reorganization that replaces a queue ID while the number stays used cannot reopen the old bundle.
- A signer rotation can return Approved to Pending. The coordinator retains previously accepted signatures.
  An app ignores departed keys for counts and uploads and skips them on import, so copies can differ.
- Creation time is unsigned. Merging a later time can extend expiry and clocks can disagree. Expiry stops
  signing and sending in the app. Existing signatures can still be used on chain.
- Coordinate numbers and sends with other admins. Different bundles can use the same number. Once the ASM uses it,
  the other action needs a new number and signatures. Other admins see no send in progress. Without a lock,
  two admins can send the same bundle, or one admin can send it twice after restart. Both pairs can cost fees
  even though only one can take effect.
- With full mempools, package relay between nodes depends on Bitcoin Core 28 or later. Under attack,
  nodes can drop the child before they fetch the reveal. Local package acceptance does not guarantee relay.
- An expired bundle can still take effect. Anyone holding a copy can broadcast a reveal, and nodes can
  mine an already waiting reveal. The ASM has no seven-day expiry.
- If approval lapses with a stuck child, then its funds remain tied up until mining or eviction.
- A child cannot rescue a refused commit. A second send may cost another set of fees if the old commit
  appears again. Losing both the bundle and the reveal after the commit is mined can lose the commit output.
- After restart and before bundle recovery there are no locks. A payment can take the coins of a send
  that dropped out of the mempool. Payments spend only confirmed coins, so a raise never evicts one.
  A new send can still spend the output of a waiting child whose bundle is not loaded, and a later raise
  can then evict that send. Load all sent bundles before using the Admin Wallet.
  Change from a payment or a send cannot be paid out before it is mined.
- Until the first sync ends, the app may omit other admins' proposals and suggest a sequence number that
  another pending proposal already uses.
- With 15-second polling, changes from other admins can take 15 seconds to arrive even on a healthy
  connection. The coordinator can delay, hide or lose bundles. A signer can upload unlimited valid bundles.
  Keep independent copies. A memory-only coordinator loses everything on restart.

## Differences from the PRD

- PRD 06 §3 requires a signed nonce for access. Offline mode checks wallet membership without sign-in.
- §4 requires a fee bump for every unconfirmed Admin Wallet send. ASM sends use only a replacement child on the Approved bundle. Ordinary sends retain the wallet fee bump.
- §5.2–3 count an update with quorum as Pending until Bitcoin confirms it. The app calls it Approved
  at quorum and Awaiting enactment in the queue. Even Sequencer Manager updates wait if the ASM
  assigns a nonzero depth.
- Approval and cancellation signatures travel in whole bundles. The signed reveal travels with the bundle.
  The app exports neither the commit nor the child.
- The seven days run from the merged creation time while the number is unused, even for a sent bundle.
  A late confirmation can change Expired when the ASM processes the reveal.
- §5.4 limits Past to enacted, canceled and expired updates. Past also includes Superseded and Outcome unknown.
  Expired and canceled bundles survive restart only through sync or saved files. A file cannot restore the outcome.
  Old ASM states and the coordinator can.
- Backend PRD §3 requires the coordinator to run the ASM and enforce current membership. The coordinator
  reads the ASM via RPC. A removed signer can still list and upload bundles with an existing token
  until logout or expiry. New signatures require current membership.
- Backend PRD §4 calls for rejecting duplicate creation. Repeated uploads merge into one bundle.

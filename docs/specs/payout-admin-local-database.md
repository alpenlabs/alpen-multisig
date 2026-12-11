# Spec: Payout admin local database

**Role:** Payout Administrator ("Admin Block Payout").
**PRD sources:** [`05-prd-payout-admin-block-payouts-update.md`](../0-prd/05-prd-payout-admin-block-payouts-update.md),
[`06-prd-hardware-signer-and-block-payouts-update.md`](../0-prd/06-prd-hardware-signer-and-block-payouts-update.md),
[`07-supplementary-false-claim-reports.md`](../0-prd/07-supplementary-false-claim-reports.md).
**Shared code:** `payout-admin-core/src/bundle.rs`, `payout-admin-core/src/past.rs`, `payout-admin-core/src/verification.rs`, `payout-admin-core/src/wire.rs`.
**Operations:** [`operations/payout-admin.md`](../operations/payout-admin.md). **Security:** [`operations/threat-model.md`](../operations/threat-model.md).

## Goal

The payout admin screens of the desktop app work without the coordinator (`orchestrator-be`).

- The app owns the state: a local database of pending bundles and past transactions.
- The coordinator does three things only: it signs admins in, it synchronizes state between apps, and it persists state.
- Offline mode is the same app without the coordinator.

## Local database

- Lives in memory. Closing the app deletes it.
- Holds pending bundles and a Past list of single transactions.
- A held bundle may contain a transaction already in the Past list.
- Admins export all pending bundles before closing the app.
- Online, the app gets the state back from the coordinator after sign-in.

## Pending and Past

- Past: a block payouts transaction that is confirmed on Bitcoin. One confirmation is enough.
- Pending: everything else, including a transaction that was broadcast and is not confirmed yet.
- Pending transactions live inside bundles. Past transactions are single transactions; Past has no bundles.
- Past transactions have no buttons.
- When a reorganization removes the confirmation of a held transaction outside the Past list, the transaction becomes pending again inside its bundle,
  under the normal rules, including the expiry of its bundle.
- For a held transaction outside the Past list, Pending or Past is computed from Bitcoin on every refresh
  (`PsbtFacts`, `place`, `Bundle::classify`); it is never stored in the bundle and never synced with it.
  The Past list of deleted bundles' transactions is stored, and the coordinator's Past list is synced
  (see "Coordinator").

## Bundle

- One "Block payouts" dialog creates one bundle (`Bundle::create`). False-claim reports pasted together are merged, as the bundler does.
- A bundle consists of the PSBTs of the block payouts transactions that the dialog created.
- The first confirmation on the Ledger in the dialog creates the bundle with every PSBT the dialog built, signed or not.
  From then on the fee rate and the claims of the dialog are fixed. Every later confirmation in the dialog adds its
  signatures to the bundle at once, so a PSBT that reaches quorum is broadcast on the next refresh, before the dialog
  closes. Closing the dialog before its first confirmation creates nothing.
- A bundle does not store the false-claim reports it was created from.
- Bundle ID: SHA-256 over the sorted transaction IDs of all its PSBTs (`BundleId::from_txids`).
  It is recomputed on every import and never read from a file.
- The signatures also cover the amount and script of every input. The PSBT carries them next to the transaction,
  and the transaction ID does not cover them. A copy of a PSBT is accepted only if they equal the spent outputs that
  the receiver's Electrum server reports (`check_inputs`). This holds for a file import, for an update from the
  coordinator, and on the coordinator.
- A bundle keeps all its PSBTs until it ends: unsigned, fully signed, confirmed, and those whose input was spent elsewhere.
  The Pending tab shows only the pending ones.
- Deletion rule (`bundle_ended`): a bundle has ended when every PSBT is 6 deep (`FINAL_CONFIRMATIONS`) or has an
  input spent in another confirmed transaction that is 6 deep, or when the bundle expired and none of its PSBTs has
  1 to 5 confirmations. Deleted bundles and stored Past entries are not reconsidered after a deeper reorganization.
- An ended bundle is deleted (`past::end_bundles`). Its transactions that are 6 deep move to the Past list; the others
  are dropped. A transaction that a bundle which stays also holds does not move; that bundle moves it when it ends.
  The move uses the confirmation facts of the same refresh that found the bundle ended; there is no new lookup.
- Each party deletes by its own clock and its own Electrum server. A deletion on the coordinator never forces an app
  to delete its copy, and a deletion in an app never deletes the coordinator's copy.
- A Past entry is a transaction ID and its block time (`PastTransaction`). The party that moved it there never checks
  it again.
- An incoming bundle is checked and held even if some or all of its transactions are already in Past.
  Each existing Past entry keeps its block time and counts as final wherever its transaction appears.
  The app shows the transaction once in Past. Normal cleanup deletes the bundle when it ends.
- On each refresh or cleanup pass, a party checks each distinct held transaction outside its Past list once,
  including transactions that were 6 deep or lost an input to a 6-deep conflicting spend on an earlier pass.
- When two PSBTs share an input (a claim or a fee coin), the app shows a notice (`shared_inputs`). Both PSBTs stay.
  Bitcoin confirms one, and the other is removed from the screens. A shared fee coin does not keep its owner from
  signing either PSBT.
- The Admin Wallet keeps a fee coin out of its own sends only while a PSBT of the local database holds this admin's
  signature for it. An unsigned PSBT that names the coin does not reserve it.

## Bundle file

One JSON file per bundle (`BundleFile`), like the proposal bundle of the other admin roles:

```json
{
  "type": "strata-block-payouts-bundle",
  "version": 1,
  "network": "regtest",
  "createdAtUnixSeconds": 1765000000,
  "psbts": ["cHNidP8B…", "cHNidP8B…"]
}
```

- It holds the type, the version, the network, one creation timestamp for the whole bundle,
  and all PSBTs as base64 text with their signatures.
- It holds no false-claim report, no "verified" mark and no list of transaction IDs.
- Bundles are exported and imported as a whole. A single PSBT cannot be imported.
- Every incoming bundle goes through `check_incoming`: type, version and network, the shape of every PSBT,
  a change output that pays an Admin Wallet change address of a signer in signers.toml (`check_change_output`),
  no transaction listed twice, the input check, the ID, and a merge into the copy that the receiver already holds.
  `Bundle::create` runs the same checks.
- After an import, each PSBT is sorted by the same rules as on every refresh: confirmed goes to Past,
  everything else stays pending inside the bundle, and a fully signed one is broadcast.
- Importing a bundle that the app already holds merges the signatures (`Bundle::merge`).
- A bundle cannot be imported while Electrum is unreachable, because the inputs cannot be checked.
- The app sends bundles to the coordinator in the same format.

## Buttons of a pending PSBT

Each PSBT inside its bundle has its own buttons:

- "Sign": grayed out while the PSBT is not verified. It stays while a fee input from this admin's Admin Wallet lacks
  this admin's signature, even when the admin's claim signatures arrived through "Paste signatures".
- "Copy signatures" and "Paste signatures" (`Bundle::paste_signatures`).
- "Rebroadcast": takes the place of "Sign" after the PSBT was broadcast.
- "Export transaction": only on a fully signed PSBT. It gives the raw transaction, for broadcasting through a third-party service.

Only "Sign" depends on verification. Bundle export and the signature buttons work on unverified PSBTs.

A PSBT is broadcast as soon as it is fully signed, even if other PSBTs of the same bundle are not.
Every app that sees a fully signed PSBT broadcasts it through its own Electrum server.
If that broadcast fails, also because Electrum cannot be reached, the PSBT shows the error and the "Rebroadcast" button.
The coordinator does not broadcast.

There is no "Import PSBT" button and no fee bump for block payouts transactions
(see [Fees](../operations/payout-admin.md#fees)).

## Verification

- One button at the top of the Pending tab. The admin pastes any number of false-claim reports.
- The app checks the false-claim reports against its own Electrum server and remembers the covered claims while it runs
  (`VerifiedClaims::record`).
- A PSBT is verified once every claim input is covered by the false-claim reports this app has checked (`VerifiedClaims::is_verified`).
  One paste can verify PSBTs in several bundles.
- False-claim reports pasted in the "Block payouts" dialog count as checked.
- Each PSBT shows whether it is verified.
- Claims in the pasted false-claim reports that no pending PSBT spends are leftovers. A PSBT that the last refresh found
  confirmed or hidden by a confirmed conflicting spend does not count; one added since then does. For them the app opens the
  "Block payouts" dialog with the leftover claims checked. Fee rate, removal of claims and "Confirm" work as usual.
  Closing the dialog before its first confirmation creates nothing.
- The app never creates a bundle by itself and offers no download of false-claim reports for leftovers.
- Co-signers get the false-claim reports outside the app. The coordinator stores no false-claim reports.
- Right before the Ledger prompt, the app checks the claims against Electrum again. For a pending PSBT it keeps, in
  memory only, the false-claim report that covers each verified claim (`VerifiedClaims::reports_for`) and checks those
  reports again: the contests are still mined, the ACK is still deep enough and the claims are unspent. They are never
  stored and never synced.

## Expiry

- A bundle expires 4 days after its creation timestamp (`BUNDLE_LIFETIME`, `Bundle::is_expired`).
  The whole bundle expires at once: every PSBT that is not confirmed by then leaves the screens, also one that was
  broadcast. An expired bundle with a transaction at 1 to 5 confirmations stays until that transaction is 6 deep;
  then it is deleted and the transaction moves to Past.
- The app and the coordinator each compare the timestamp against their own clock.
- The timestamp is not part of the bundle ID. When two copies carry different timestamps, the later one counts,
  so a copy can lengthen the 4 days but never shorten them.
- A timestamp in the future is cut to the receiver's current time.
- A transaction that confirms after its expired bundle was deleted appears in Past once its bundle file is imported again.

## Coordinator

- Signs admins in, against `signers.toml`.
- `GET /api/v1/payout-admin/bundles` (`wire::BUNDLES`) returns every bundle the coordinator holds as a `BundleFile`.
- `POST` to the same route takes a `BundleFile`, runs `check_incoming`, persists the merged bundle and returns it.
- Every 30 seconds it applies the deletion rule with its own clock and Electrum server, deletes the bundles that
  ended and moves their 6-deep transactions to its Past list (memory, or Postgres table `payout_admin_past`).
  The coordinator keeps every Past entry forever, including while a stored bundle holds the transaction again.
- Uploads merge into the stored copy under one lock, after the Electrum check. Cleanup takes the same lock and
  compares creation timestamps. A renewed bundle stays until the next pass. Signatures do not affect deletion.
- `GET /api/v1/payout-admin/past` (`wire::PAST`) returns the Past list, with sign-in like the bundle route:
  `[{"txid": "<hex>", "blockTimeUnixSeconds": 1765000000}]`; `blockTimeUnixSeconds` is `null` if Electrum did not say.
- Valid uploads are stored even when every transaction is already in Past.
- Each upload fetches its parent transactions once. Cleanup trusts the stored inputs and looks up only chain facts.
- Only Electrum's explicit "transaction not found" answer makes a transaction unknown; then the coordinator looks for
  a conflicting spend, and a transaction is never its own conflict. Any other Electrum error leaves the pass unanswered.
- While its Electrum server is unreachable or does not know an input yet (`ChainUnavailable`, `UnknownInput`),
  it answers with a retryable error, not a refusal.
- It does not broadcast, stores no false-claim reports and has no notion of "verified".
- The app skips a listed file identical to its held bundle file. It checks every other listed file with
  `check_incoming` before merging it, even if the coordinator listed the same file on an earlier sync.
- The app polls the coordinator every 15 seconds.
- Upload invariant: if the app holds a bundle, then it uploads it to the coordinator. The app queues a bundle when it is
  created, imported, gains signatures, or an imported copy lengthened its life, and every screen action refreshes at
  once, which uploads the queue. While not signed in, the bundle stays queued; sign-in adds every held bundle of the
  loaded payout configuration to the queue and keeps the bundles already queued for another one.
  An upload leaves the queue only when the coordinator's answer passes the same checks and holds every signature
  that was sent, or when the coordinator refused it for good as an invalid bundle (HTTP 400, 409, 413, 415 or 422).
  Every other failure, 408 and 429 included, keeps it queued. A failed upload or lookup holds back only its own bundle;
  the other uploads and the download go on.
- If the app has signed in to a coordinator since it started and a bundle is in the upload queue, then the bundle is
  not deleted, even if it ended (`LocalDatabase::may_delete`). An app that never signs in deletes as usual; its local
  database dies when it closes.
- During sync the app also gets the coordinator's Past list. Each sync checks every entry that the app's Past list
  does not have with the app's own Electrum server. An entry with 6 confirmations goes to Past with the block time
  this app read. Any other entry or a failed lookup leaves nothing in the app and is checked again if the coordinator
  lists it on the next sync. So every entry of a Past list had 6 confirmations when its party took it.
- An import or coordinator bundle can contain transactions already in the app's Past list. Those entries stay there.
- The app reports refused files from the checks of the current sync.
- The app uploads only bundles of the loaded network and signers.toml. Bundles of another payout configuration stay
  in the local database and never go to this coordinator.

The app and the coordinator run the same checks from `payout-admin-core`. The crate already holds the PSBT
and false-claim report code that both sides use, so a check cannot differ between them.

## Offline mode

Offline looks like online, with two differences:

- No sign-in at the coordinator. An offline button takes its place.
- No synchronization with the coordinator.

Everything else works as online. Admins exchange bundle files, import bundles first and verify false-claim reports second.
A disconnect keeps the local database, so a later sign-in merges it with the coordinator.
Offline, closing the app without exporting loses the Pending and Past lists.

## Invariants

1. If a PSBT exists in a local database or on the coordinator, then its unsigned transaction never changes;
   only signatures are added.
   Enforced by `Bundle::merge` and `Bundle::merge_psbt` in `bundle.rs`, which refuse a copy whose unsigned
   transaction or spent outputs differ (`BundleError::TransactionChanged`).
   Claims are removed only in the "Block payouts" dialog, before the PSBT exists.
2. If a PSBT is accepted into a local database or by the coordinator, then the amount and script of every input
   equal the spent output on Bitcoin.
   Enforced by `check_inputs` in `bundle.rs`, which `check_incoming` and `Bundle::create` call for every PSBT.
3. If a PSBT is shown as verified, then this app has checked, since it started, false-claim reports that cover
   every claim input of the PSBT.
   Enforced by `VerifiedClaims::is_verified` in `verification.rs`; `VerifiedClaims::record` takes only reports
   that `report::verify_reports` found valid.
4. If the app asks the Ledger to sign a PSBT, then the PSBT is verified.
   Enforced by `sign_block_payouts_tx` in `desktop-app/src-tauri/src/application/payout_admin.rs`, which calls
   `LocalDatabase::signable` (`VerifiedClaims::is_verified`), followed by the Electrum check of the claims.
5. If "verified" is set, then this app set it. It is never read from a bundle file or from the coordinator.
   Enforced in `verification.rs`: `VerifiedClaims` has no `Deserialize` and grows only through `VerifiedClaims::record`.
   `BundleFile` has no such field and refuses unknown fields.
6. If a transaction is in Past, then it is confirmed on Bitcoin.
   Enforced by `place` in `bundle.rs`, which returns `PsbtPlace::Past` only for at least one confirmation;
   by `past::end_bundles`, which moves only transactions with `FINAL_CONFIRMATIONS`; and by
   `LocalDatabase::take_past`, which takes a coordinator entry only after its own Electrum server found it 6 deep.
7. If a PSBT is in a bundle that has not expired, its transaction is outside the Past list and unconfirmed on Bitcoin,
   and none of its inputs is spent in another confirmed transaction, then the PSBT is shown in Pending. This also holds
   after a reorganization.
   Enforced by `place` and `Bundle::classify` in `bundle.rs`, from facts read on every refresh,
   and by `bundle_ended`, which keeps the bundle until all its PSBTs are final.
8. If an input of a transaction is spent in another confirmed transaction, then the transaction is removed from the screens.
   Enforced by `place` in `bundle.rs`, which returns `PsbtPlace::Hidden`.
9. If an update is valid, then the coordinator accepts it.
   Enforced by `check_incoming` and `Bundle::merge` in `bundle.rs`: a merge is a union of signatures and the later
   timestamp, so the order of updates does not matter.
10. If a transaction is in a Past list, then it stays there, counts as final for every bundle that holds it, and is
    never shown as pending. `PastTransaction::final_facts` supplies its status during cleanup and refresh.
11. If a bundle is deleted, then it ended by the deletion rule, and exactly its 6-deep transactions that no staying
    bundle holds move to Past, with the facts of the same refresh.
    Enforced by `bundle_ended` and `past::end_bundles`, called by `LocalDatabase::refresh` and `Service::delete_ended`.
12. If the coordinator deletes a bundle, then its creation timestamp is the one the cleanup pass classified
    (`Database::end`).
13. Upload: if the app has signed in to a coordinator since it started and a bundle is in its upload queue, then the
    app does not delete the bundle. A bundle leaves the queue only on an acknowledgment or a refusal as invalid.
    Enforced by `LocalDatabase::may_delete`, which `LocalDatabase::refresh` passes to `past::end_bundles` and checks
    again before it removes a bundle.
14. If a transaction is in a party's Past list, then the party never asks Electrum about it again.
    `past::confirmation_checks` selects every other held transaction once per refresh or cleanup pass.
15. If two uploads of the same bundle arrive at the same time, then the stored bundle holds the signatures of both.
    Enforced by `Database::save`, which reads, merges and writes under one lock.
16. If data comes from the coordinator, then the app stores it only after its own check passed, merged into its own
    bundles or its own Past list. It stores nothing else about the coordinator's data (`LocalDatabase::receive`,
    `LocalDatabase::take_past`).

## Why no merge rules are needed

Every synced fact is either add-only and checkable by everyone, or read from Bitcoin.

- A PSBT is named by its transaction ID, which does not change when signatures are added.
- The inputs are checked against Bitcoin before a copy is accepted, so all copies of a PSBT ask for the same signatures.
- Signatures only accumulate: merging is a union.
- Pending or Past depends on confirmation alone, which each party reads from its own Electrum server.
  Whether a transaction was broadcast is not synced.
- The timestamp merges by taking the later one.

## Accepted consequences

- Fees cannot be bumped. A higher fee means a new bundle and new signatures.
- A broadcast transaction that is not confirmed is still pending. If confirmation takes longer than 4 days, its bundle expires.
- Two admins who create bundles from the same false-claim reports get two similar bundles. The admins decide which one to sign.
  The other one disappears when its inputs are spent.
- An admin who pastes false-claim reports before the matching bundle has arrived gets the "Block payouts" dialog for claims
  that another admin's bundle already covers.
- The bundler's split of claims into transactions is not deterministic, so two bundles can overlap partially.
  When one transaction confirms, claims that were only in the removed transaction need a new bundle.
  The app does not point this out.

## PRD deviations

Numbering continues the payout admin deviations D9 to D11.

- **D12:** PRD sections 6.2.1 and 6.3 define Past as "broadcast", with the statuses Unconfirmed and Confirmed.
  Here Past means confirmed. A broadcast transaction that is not confirmed is pending. As section 6.3 asks, Past has
  no time limit: the coordinator keeps each Past entry even if a later upload holds the transaction.
- **D13:** PRD section 6.3.1 puts "Rebroadcast" and "Copy to clipboard" on unconfirmed Past transactions.
  Here "Rebroadcast" and "Export transaction" are on pending PSBTs, and Past has no buttons.
- **D14:** PRD section 6.2.4 asks for import and export of any pending transaction. Bundles are imported and exported
  as a whole. A single transaction can only be exported as a raw transaction, and only when fully signed.
- **D15:** PRD section 6.2.9 counts the 4 days from the first signature. A bundle counts them from its creation.
- **D16:** PRD section 6.2.9.1 asks to delete expired transactions from the backend. This holds for ended bundles:
  the coordinator deletes a bundle once it ended, and an expired bundle ends unless a transaction of it has 1 to 5
  confirmations. A PSBT whose input was spent stays inside its bundle, hidden, until the bundle ends.

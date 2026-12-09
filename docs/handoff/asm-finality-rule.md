# Handoff: final proposal labels and Bitcoin reorganizations

This branch (`fix-manual-send-cancel`) is a reference, not a merge candidate.
AMA-45 is fixed by the smaller branch `fix-manual-send-promote`.
This note records the reorganization problem that this branch solved, so that it can become its own ticket.

## The problem

The orchestrator writes final labels into its database: Enacted, Canceled, Superseded and Expired.
On `main`, it writes them as soon as the ASM state at the Bitcoin tip implies them.
A final label is never revisited.

A Bitcoin reorganization can undo the block that the label was based on.

- Example: an update's reveal is mined in block 100.
  The orchestrator reads the ASM at the tip, sees the update applied, and writes Enacted.
  A reorganization replaces block 100, and the reveal does not make it into the new chain.
  The orchestrator still says Enacted. Nothing was enacted.
- The same happens for Superseded: a different action uses the number at the tip, the orchestrator retires the proposal, and the reorganization removes that action.
  The proposal could still be sent, but no screen offers it.

A second, related problem: a cancel and the activation of its target can land in the same block.
The ASM applies due updates before it reads the block's transactions, so the update wins and the cancel fails.
Reading only the tip state afterwards cannot tell an enacted update from a canceled one.

## The rule this branch implements

- If the orchestrator stores Enacted, Canceled or Superseded, then the ASM state six blocks below the ASM's current block implied that label at the time of the write.
- If only the tip implies a label, then the API returns it as `provisional_status` ("not yet final"), keeps the record in In progress and hides its action buttons. A later read can change the word.
- For a queued update that left the queue, the queue at the end of the block before its activation height decides between Enacted (still queued, so applied) and Superseded (canceled offline).
  If that historical state is unavailable, the record stays in progress.
- Reorganizations deeper than six blocks are an accepted risk.

## Where the code is on this branch

- `orchestrator-be/src/infrastructure/asm_rpc.rs`: `proposal_states` reads the tip state and the state six blocks below; `anchor_at` calls `strata_asm_getAnchorState(block_hash)`.
- `orchestrator-be/src/infrastructure/bitcoin_rpc.rs`: `ancestor_at` walks block headers back from the ASM's block, so both states are on the ASM's branch even when Bitcoin's tip moves.
- `orchestrator-be/src/application/proposals.rs`: `observe_proposal`, `queued_at_activation`, `reconcile_one` and the `Provisional` map.
- `orchestrator-be/src/handlers/proposals.rs`: `provisional_status` on list and detail responses.
- `desktop-app/src/lib/proposal-status.ts`: shows the provisional word as not final.
- Tests: unit tests in `proposals.rs` (`pending_used_number_only_retires_when_buried`, `late_read_distinguishes_an_offline_cancel_from_an_applied_update`, `manual_send_promotes_partial_and_approved_records_then_finalizes_at_depth`) and `bitcoin_rpc.rs` (`ancestry_tests`).
  Regtest: `manual_update_is_enacted_only_after_six_blocks` and `different_update_supersedes_pending_only_after_six_blocks` in `e2e-tests/tests/manual_send/mod.rs`.
- Docs: "Proposal state comes from the ASM" in `docs/specs/proposal-lifecycle-seqno-truth.md`, and the accepted risks in `docs/operations/threat-model.md`.

## Why it was cut from AMA-45

- AMA-45 only needs the orchestrator to notice a manually sent update in the ASM queue.
- The rule touches every final label, not only manual sends, and adds about 600–700 lines including tests.
- AMA-47 (offline creation) runs with the orchestrator down, so the rule does not help it either.

## Other work on this branch that was not carried over

- The app reads each online proposal's state from the ASM and checks it before Approve, Prepare, Send and Resend (commit c3b2b6ee).
- Sequence numbers above 2^53 travel as decimal text between the app and the webview.
- The manual screen checks the ASM before Sign and Send, offers "Create cancel" after importing a queued update's bundle, and accepts a bundle with zero signatures.
  AMA-47 can take these from here: `desktop-app/src-tauri/src/infrastructure/asm_proposal_state.rs`, `desktop-app/src-tauri/src/commands/proposal_state.rs` and `use-manual-proposal.ts`.
  The cancel builder should not require the target's sequence number: the ASM queue holds no sequence number, so a cancel picked from the queue cannot supply one.

## Open points for the new ticket

- A cancel sent from the manual screen still ends as Expired online, and its target as Superseded, although the cancel worked.
- The six-block wait delays every final label by about an hour on mainnet. Decide whether screens should show the provisional word or the old label meanwhile.
- The rule needs `strata_asm_getAnchorState` for blocks six deep. Confirm that every deployed ASM node keeps that history.

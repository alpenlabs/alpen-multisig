# Strata Multisig end-to-end tests

Use the workspace's pinned Rust nightly and put Bitcoin Core 30.2 (`bitcoind`) on `PATH`.
The first build needs access to the Alpen git dependencies.

## ASM admin flows

[The four flows](tests/e2e_asm_admin.rs) each start a fresh regtest node and an ASM worker.
They run the Rust app in process with two independent wallets and databases. The native session
is process-wide, so each app signs in with its own mnemonic before an online refresh.
A local RPC endpoint serves the worker's latest and old states. A second one answers without old states. A small [Electrum adapter](tests/asm_admin/electrum.rs)
reads confirmed history from Bitcoin Core and submits transactions to the same node.
Every deposit and pair is mined before the next wallet sync.

- **Propose to Enacted** checks both apps from Pending through Approved and Awaiting enactment
  to Enacted. After restart the sender starts empty and downloads the bundle. It shows Outcome unknown
  if the ASM node has no old states and Enacted if the node keeps them.
- **Cancel** sends a separate co-signed cancel before activation. Both apps show Canceled for
  the update and Enacted for the cancel. The ASM signer set stays unchanged past activation.
  A restarted app finds both outcomes in old ASM states.
- **Outcomes from the coordinator** enacts one update and cancels another while a coordinator looks up the outcomes.
  A restarted app whose ASM node has no old states shows Outcome unknown without the coordinator. With it the app
  shows Enacted and Canceled as "unverified", until its own ASM node has the old states.
  Both sources show the same number of blocks until an outcome is final.
  The coordinator pauses 30 seconds between two passes, so this flow waits for the next one.
- **Offline** exchanges exported bundle text in both directions. The coordinator starts only after
  enactment. On sign-in the app uploads the complete bundle.

Each send checks the mined pair against the preview and returned TXIDs, including both fees and
the commit's replace signal. The [fixture](src/fixtures/signer_update_enacted.rs) gives signer
updates a five-block wait. Both apps refresh after every block. An observer that misses a block
at activation must show Outcome unknown until it looks up old ASM states.

The flows are ignored by default because they launch the separately built coordinator binary.
Build and run with in-memory storage from the workspace root.

```sh
cargo build -p orchestrator-be
cargo test -p alpen-multisig-e2e-tests --test e2e_asm_admin -- --ignored memory_
```

With `DATABASE_URL` set to a disposable Postgres service whose user can create databases,
run the Postgres cases. SQLx isolates each case in a fresh database. The coordinator runs the
migrations. CI runs both storage modes by omitting the name filter.

```sh
cargo test -p alpen-multisig-e2e-tests --test e2e_asm_admin -- --ignored postgres_
```

## Protocol tests

```sh
cargo test -p alpen-multisig-e2e-tests
```

These regtest suites skip when `bitcoind` is missing.

- [Harness smoke test](tests/e2e_harness_hello_world.rs) checks that the worker processes mined blocks.
- [Council rotation](tests/e2e_council_rotation.rs) checks administrator authorization, activation,
  cancellation and which quorum can trigger Defcon 1 after rotation.
- [Defcon](tests/e2e_defcon_probe.rs) checks the signing message and delayed or canceled safe harbor activation.
- [Safe harbor address](tests/e2e_safe_harbor_address.rs) covers activation, cancellation and a frozen
  destination that stays unchanged even after the update leaves the queue.
- [Verification key update](tests/e2e_vk_update_enacted.rs) checks that the checkpoint subprotocol
  holds the pending OL key while the active key remains unchanged.

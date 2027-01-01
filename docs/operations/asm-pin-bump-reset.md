> **Outdated** — Coordinator reset instructions. Existing databases must be recreated. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Runbook: resetting state after an ASM pin bump

**Applies to:** any bump of the `alpenlabs/asm` pin that changes the admin wire format.
**Used for:**

- `e0461f8` → `v0.1-alpha.11`, for Security Council
  ([ADR-007](../architecture/adrs/007-asm-pin-for-security-council.md)).
- `v0.1-alpha.11` → `v0.5.0-rc.1`, for P2WPKH signers and the Harbor rename
  ([ADR-008](../architecture/adrs/008-asm-pin-v0.5-signer-address.md)). Run on the local stack in
  Phases 5 and 7 of [`asm-v0.5-signer-address.md`](../specs/asm-v0.5-signer-address.md).

- `v0.5.0-rc.1` → `v0.6.2` ([ADR-009](../architecture/adrs/009-asm-pin-v0.6.md)). The coordinator deletes its
  ASM bundles on its first start. Skip step 1.

The environment is reset with `./scripts/local-stack.sh --clean`, which covers steps 1 and 3 below.

## Why this is mandatory, not hygiene

Admin actions are SSZ unions. `UpdateAction` gained `StrataSecurityCouncilMultisig` **inserted at
selector 3**, which shifts `OperatorSet` and every later variant by one. Two consequences follow,
and neither produces an error:

- An `action_hex` persisted before the bump decodes to a **different action** after it. An
  operator-set update becomes a sequencer update, and so on down the list. Nothing rejects it —
  the bytes are structurally valid, they just mean something else now.
- `ActionId` hashes the sequence number and serialized action bytes. An old row therefore keeps its ID even if the new codec interprets its bytes as a different action.

There is also a schema break the compiler cannot see: `AdministrationInitConfig` and
`ConfirmationDepths` derive `Deserialize` with no `#[serde(default)]`, so any params file missing
the four new fields fails to deserialize at startup.

At `v0.5.0-rc.1` the break is different, and louder:

- A signer-set `action_hex` from before the bump no longer decodes. Its signers shrink from 33-byte
  keys to 20-byte P2WPKH programs, so decoding fails closed instead of meaning something else.
- Every signature collected before the bump fails verification. The signed message gained a
  `Network:` line, lists members as bech32, and says `Harbor` instead of `Harbour`.

Skipping any step below leaves the system in a state where the wrong thing happens quietly.

## Procedure

Run these in order. Steps 1–3 are independent of each other; step 4 verifies all of them.

### 1. Orchestrator database

Pre-bump proposals are unreadable. Either reset the database or mark every pre-bump proposal
terminal.

```bash
# Local dev (in-memory repo): nothing to do; restart the process.

# Postgres:
psql "$DATABASE_URL" -c 'TRUNCATE proposals, proposal_signatures CASCADE;'
```

> **Postgres runs in the local stack, and a bare `docker compose down -v` misses it.** Only
> `docker-compose.local.yml` declares the `postgres` service — the default `docker-compose.yml` picked
> up by a bare `docker compose` in `staging/` does not, so it tears down bitcoin, electrs and the ASM
> runner while leaving the database untouched. The pre-bump proposals survive, which is the exact
> failure this runbook exists to prevent. Always name the file, or use the script in step 3 that
> already does.

For a deployment with history worth keeping, mark instead of truncating, and record the bump
boundary so the rows are never re-decoded:

```sql
UPDATE proposals SET status = 'expired'
WHERE status IN ('pending', 'approved');
```

### 2. ASM runner binary and its database

The runner must be rebuilt from the **same** commit as the workspace pin, and its database
discarded — it holds anchor states produced by the old STF.

```bash
git submodule update --init --recursive          # asm/ now at the new pin
cargo build --release --bin strata-asm-runner --manifest-path asm/Cargo.toml

rm -rf /tmp/asm-runner-db /tmp/asm-runner-moho-db  # [database] asm_path and moho_path in asm-config.toml
```

Under Docker Compose the equivalent is a rebuild without cache plus a volume drop:

```bash
docker compose -f staging/docker-compose.local.yml down -v
docker compose -f staging/docker-compose.local.yml build --no-cache asm
```

### 3. Regtest datadir

Genesis carries the admin params, so an existing chain still has the authority set from its original genesis. The chain has to be recreated.

```bash
# Local stack — the canonical path. Wraps `down -v` on docker-compose.local.yml, so it drops the
# bitcoin, electrs and ASM volumes *and* removes the Postgres container along with them.
./scripts/local-stack.sh --clean

# By hand, if you are not using the script — name the compose file explicitly:
docker compose -f staging/docker-compose.local.yml down -v
```

Confirm `staging/asm-params.template.json` matches the pinned `AsmParams` before restarting. The
`e2e-tests` lib tests deserialize both it and `scripts/asm-params.example.json`, so a green
`cargo test --workspace` already proves the shape. At `v0.5.0-rc.1` ([ADR-008](../architecture/adrs/008-asm-pin-v0.5-signer-address.md)):

- each role lists `"signers"` as P2WPKH addresses on the anchor's network, which the runner checks;
- the depths and the bridge field say `safe_harbor_*`;
- `Checkpoint` carries `sequencer_key`;
- `anchor.epoch_start_timestamp` is the timestamp of the anchor's difficulty epoch start, checked
  against L1 at startup. On regtest that is the genesis block, `1296688602`.

The runner config (`staging/asm-config-regtest.toml`, `scripts/asm-config.toml`) moves with the pin
too: `asm_path`/`moho_path`, `hashblock_connection_string`, and an `[execution]` section. `bitcoind`
must publish `zmqpubhashblock`.

> **The staging `safe_harbor_address` is a throwaway.** Its payload is the secp256k1 generator
> point, whose private key is `1`. That is fine for regtest and must never reach any other
> environment. The production value is an open question with Alpen — see
> [`specs/security-council.md`](../specs/security-council.md) §9.

### 4. Verify

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The e2e suites that boot a real regtest ASM are the ones that matter here — they skip themselves
when `bitcoind` is not in `PATH`, so check they actually ran rather than trusting a green summary.

Then confirm the runner is serving the new authority set. The ASM container reaching `healthy` is
already evidence the params file deserialized — a missing field aborts startup — but that says
nothing about *which* authorities are in genesis:

```bash
curl -s localhost:8080 -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"strata_asm_getStatus","params":[]}' | jq .
```

Two things to read off it: `cur_block.height` restarted from a low number rather than continuing the
old chain, and the served state actually contains the new signers. `cur_state` is the anchor state's
raw SSZ bytes, a JSON byte array. Signers are stored as their 20-byte witness program, so grep it for
the program of a council signer from `staging/asm-params.template.json`. `dbd33038…c07e` is
`bcrt1qm0fnqwycsmy5mtnkjxfg40x2es3u8sr7zzrfw8`:

```bash
curl -s localhost:8080 -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"strata_asm_getStatus","params":[]}' \
  | python3 -c "import json,sys; s=bytes(json.load(sys.stdin)['result']['cur_state']).hex(); \
      print('council in genesis' if 'dbd330389886c94dae7691928abccacc23c3c07e' in s else 'OLD GENESIS')"
```

`council in genesis` is the pass. `OLD GENESIS` means the datadir survived step 3 and the chain still
carries the old authority set.

## What does not need resetting

- Desktop app state and the admin wallet: no admin-action bytes are persisted there.
- Electrum / Bitcoin Core beyond the regtest datadir.
- Signer mnemonics and hardware wallet configuration.

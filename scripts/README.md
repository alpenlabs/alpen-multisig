# Scripts

Helper scripts for development and testing of the Strata Multisig project.

## Table of Contents

- [Local Docker Stack](#local-docker-stack) — Full stack via Docker Compose
- [Fee Estimation Data Generator](#fee-estimation-data-generator) — Populate regtest for fee estimation
- [WebDriver E2E Tests](#webdriver-e2e-tests) — Full UI test suite on real Tauri binary
- [Trezor emulator setup](#trezor-emulator-setup) — Prerequisites and `config.json`
- [Bitcoin regtest node](#bitcoin-regtest-node) — Standalone bitcoind for ASM runner
- [ASM Runner](#asm-runner) — Strata ASM binary
- [Trezor emulator](#trezor-emulator) — Emulated Trezor device
- [Ledger emulator](#ledger-emulator-speculos) — Emulated Ledger device

---

## Local Docker Stack

Manages a complete local development stack via Docker Compose: Bitcoin, Electrum, ASM, PostgreSQL, Orchestrator, and Regtest Dev API.

**Compose file:** `staging/docker-compose.local.yml`. The Bitcoin entrypoint runs `bitcoind` as a child process and forwards shutdown signals to it.

### Prerequisites

- Docker and Docker Compose v2 in PATH
- ASM submodule populated: `git submodule update --init asm`

### Quick Start

```bash
# Start the full stack
./scripts/local-stack.sh

# Check status
./scripts/local-stack.sh --status

# Stop the stack
./scripts/local-stack.sh --stop

# Clean start (removes volumes)
./scripts/local-stack.sh --clean
```

### All Options

| Flag | Description |
|---|---|
| `--clean` | Remove all stack volumes (`bitcoin-data`, `asm-data`, `electrs-data`) and the generated `scripts/asm-params.json` before starting |
| `--orchestrator` | With `--clean`: also prune orchestrator Docker build cache |
| `--regtest-dev-api` | With `--clean`: also prune regtest-dev-api Docker build cache |
| `--no-build` | Use existing Docker images (skip build) |
| `--no-orchestrator` | Start only `postgres`, `asm`, `bitcoin` and `regtest-dev-api` (for local `cargo run -p orchestrator-be`). `electrs` is not started, so wallet sync does not work. |
| `--stop` | Stop all containers |
| `--status` | Show container status |
| `-h` | Show help |

### Services and Ports

| Service | Port | Description |
|---|---|---|
| `bitcoin` | 18443 | Bitcoin Core regtest RPC |
| `electrs` | 60401 | Electrum indexer (wallet sync — R2) |
| `asm` | 8080 | Strata ASM runner admin RPC |
| `postgres` | — | PostgreSQL database (internal Docker network only, not published to the host) |
| `orchestrator` | 3000 | Backend API (skipped with `--no-orchestrator`) |
| `regtest-dev-api` | 3001 | Mining/faucet helper |

### Electrum indexer

electrs runs alongside bitcoind and exposes the Electrum protocol on port **60401**.

**Local URL:** `tcp://127.0.0.1:60401`

**Smoke test (after `./scripts/local-stack.sh`):**

```bash
./scripts/smoke-electrs.sh
# Expected: OK: electrs is up and indexing.
```

### Development Workflows

**Full stack locally:**
```bash
./scripts/local-stack.sh
```

**With orchestrator running from source (for hot reload):**
```bash
# Terminal 1: start stack without orchestrator
./scripts/local-stack.sh --no-orchestrator

# Terminal 2: run orchestrator from source (in-memory storage: the stack's
# Postgres is not reachable from the host)
BITCOIN_RPC_USER=user BITCOIN_RPC_PASS=password cargo run -p orchestrator-be

# Terminal 3: (optional) watch logs
docker compose -f staging/docker-compose.local.yml logs -f
```

**Clean rebuild of specific service:**
```bash
./scripts/local-stack.sh --clean --orchestrator
```

### Local helpers

These commands need the stack running; they call the `regtest-dev-api` container:

```bash
# Mine blocks
./scripts/local-stack.sh --mine 5

# Fund an address (default: 1 BTC)
./scripts/local-stack.sh --fund bcrt1q... 0.5

# Mine 1 block
./scripts/local-stack.sh --mine 1
```

### Endpoints

```bash
# Health check
curl http://localhost:3000/api/v1/health

# Mine blocks
curl -X POST http://localhost:3001/mine?count=1

# Fund address
curl -X POST http://localhost:3001/faucet \
  -H "Content-Type: application/json" \
  -d '{"address":"bcrt1q...","amount_btc":1.0}'

# ASM status
curl -X POST http://localhost:8080/ \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"strata_asm_getStatus","id":1}'
```

---

## Fee Estimation Data Generator

Populates regtest with confirmed transactions so Bitcoin Core's `estimatesmartfee` returns valid fee estimates. The desktop app uses these estimates for the Slow/Medium/Fast fee presets.

### Why it's needed

On a fresh regtest chain, `estimatesmartfee` returns errors until enough blocks contain transactions with fee data. Without this data, the app falls back to static min-relay rates (1 sat/vB) instead of showing realistic fee estimates.

The script generates transactions across multiple blocks to ensure estimates work for all three confirmation targets:
- **Fast** (1 block)
- **Medium** (6 blocks)
- **Slow** (12 blocks)

### Quick Start

```bash
# Start the Docker stack first
./scripts/local-stack.sh

# Generate fee estimation data (default: 25 rounds × 5 txs = 125 transactions)
./scripts/generate-fee-data.sh

# Check current estimates without generating more data
./scripts/generate-fee-data.sh --check
```

### All Options

| Flag | Description | Default |
|---|---|---|
| `--rounds N` | Number of send-then-mine rounds | 25 |
| `--txs-per-round N` | Transactions per round | 5 |
| `--mine-extra N` | Extra empty blocks to mine at the end | 6 |
| `--vary-fees` | Generate different fee rates for Fast/Medium/Slow targets | — |
| `--check` | Show current estimates without generating | — |
| `-h` | Show help | — |

### Common Workflows

```bash
# Generate data with defaults (recommended for fresh regtest)
./scripts/generate-fee-data.sh

# Generate more data for better estimate accuracy
./scripts/generate-fee-data.sh --rounds 50 --txs-per-round 10

# Generate with varied fee rates (experimental, see limitations below)
./scripts/generate-fee-data.sh --vary-fees

# Just check if estimates are working
./scripts/generate-fee-data.sh --check

# Generate with extra blocks at the end (for testing deep confirmation targets)
./scripts/generate-fee-data.sh --mine-extra 20
```

### How it works

**Default mode:** Each round sends N self-transactions via `sendtoaddress` (wallet RPC), then mines 1 block. Repeats for the configured number of rounds.

**Varied fees mode (`--vary-fees`):** Attempts to create fee differentiation by:
1. Sending 200 congestion TXs at 1 sat/vB
2. Sending 100 TXs at 30 sat/vB (fast tier), mining 1 block
3. Sending 100 TXs at 15 sat/vB (medium tier), mining 5 blocks
4. Sending 100 TXs at 3 sat/vB (slow tier), mining 11 blocks

### Expected output

```
=== current fee estimates ===
  target=1: 0.00001000 BTC/kvB (1000 sat/kvB, ~1.00 sat/vB) [blocks=1]
  target=6: 0.00001000 BTC/kvB (1000 sat/kvB, ~1.00 sat/vB) [blocks=6]
  target=12: 0.00001000 BTC/kvB (1000 sat/kvB, ~1.00 sat/vB) [blocks=12]
```

If you see "ERROR" or "NO ESTIMATE" for any target, run the script with more rounds or check that the Docker stack is running.

### Regtest limitations

**Important:** Regtest cannot simulate realistic fee differentiation because blocks are too large (4MB default). All transactions fit in a single block regardless of fee rate, so `estimatesmartfee` returns similar values for all targets.

To test different fee rates (Fast > Medium > Slow), you need:
- **Testnet or signet** with real mempool congestion, OR
- **Custom regtest** with reduced block size: add `-blockmaxweight=40000` to bitcoind config (requires modifying Docker entrypoint)

For most development purposes, the default mode is sufficient to verify that fee estimation works and doesn't fall back to static rates. The app will show the same rate for all three presets, but the estimation pipeline is exercised correctly.

---

## WebDriver E2E Tests

End-to-end UI tests for the Tauri desktop app using WebdriverIO + `tauri-driver` + WebKitWebDriver. Runs against the real Tauri binary with the full Docker stack.

### Prerequisites

| Requirement | How |
|---|---|
| Docker + Docker Compose | Already installed |
| Node version in `.nvmrc` | From the repository root, `nvm install` |
| `tauri-driver` | `cargo install tauri-driver --locked` |
| `WebKitWebDriver` | `sudo apt install webkit2gtk-driver` |
| Graphical session | Run from desktop (not SSH-only) |

### Quick Start

```bash
# Full run: clean stack → build Tauri → run all 6 e2e specs → stop stack
./scripts/run-e2e.sh --clean --stop-after
```

### All Options

| Flag | Description |
|---|---|
| `--clean` | Clean Docker volumes before starting the stack |
| `--no-build` | Skip Docker image build (use existing images) |
| `--stop-after` | Stop the stack after tests complete |
| `--skip-stack` | Assume the stack is already running (only run tests) |
| `--skip-tauri-build` | Skip Tauri binary build (use existing `target/debug/desktop-app`) |
| `-h` | Show help |

### Common Workflows

```bash
# First run (clean everything, full build)
./scripts/run-e2e.sh --clean --stop-after

# Re-run after code changes (reuse Docker images, rebuild Tauri)
./scripts/run-e2e.sh --stop-after

# Fast re-run (reuse Docker images + Tauri binary)
./scripts/run-e2e.sh --skip-stack --skip-tauri-build --stop-after

# Keep stack running after tests (for debugging)
./scripts/run-e2e.sh --skip-stack --skip-tauri-build
```

### Test Suite (6 specs, run in dependency order)

| # | Test | Purpose |
|---|---|---|
| 1 | `wallet-smoke` | Login with mnemonic → reach `/proposals` |
| 2 | `admin-wallet-panel` | Admin Wallet panel lifecycle (independent) |
| 3 | `fee-bump` | Wallet panel balance flow (independent) |
| 4 | `proposal-add-signer` | Create signer-update proposal + sign |
| 5 | `proposal-co-sign-mnemonic` | Co-sign with second mnemonic (quorum) |
| 6 | `proposal-broadcast-quorum` | Send proposal → commit→reveal→confirmed |

Specs 4–6 are sequential: each depends on the previous one's state.

> `run-e2e.sh` **overwrites** `desktop-app/.env` with the local stack values, and creates
> `orchestrator-be/.env` if it does not exist. Back up your own `desktop-app/.env` first.

### Individual Specs (manual)

```bash
cd desktop-app/e2e-webdriver

# Build the Tauri binary first (if not already built)
cd ../ && npm run tauri build -- --debug --no-bundle && cd e2e-webdriver

# Run a single spec (skip Tauri rebuild)
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/wallet-smoke.e2e.js
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/admin-wallet-panel.e2e.js
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/fee-bump.e2e.js
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/proposal-add-signer.e2e.js
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/proposal-co-sign-mnemonic.e2e.js
SKIP_E2E_BUILD=1 npx wdio run wdio.conf.js --spec ./test/specs/proposal-broadcast-quorum.e2e.js
```

### Troubleshooting

| Symptom | Fix |
|---|---|
| `tauri-driver not found` | `cargo install tauri-driver --locked` or set `TAURI_DRIVER_PATH` |
| Port 4444 in use | `pkill -f tauri-driver` |
| Tests hang at login | Stack not running or `.env` URLs wrong |
| Broadcast fails at prepare | Check `desktop-app/.env` has `BITCOIN_RPC_*` vars matching Docker creds |
| `e2e-admin-wallet-external-address-0` not found | Admin Wallet sync failed — verify `BITCOIN_RPC_URL`, `BITCOIN_RPC_USER`, `BITCOIN_RPC_PASS` in `desktop-app/.env` |

---

## Trezor emulator setup

### Prerequisites

- `trezord-go` in PATH (Trezor Bridge)
- `uv` (Python package manager used by the Trezor firmware repo)
- `python3` (the scripts use it to read `config.json`)
- A local clone of [`trezor-firmware`](https://github.com/trezor/trezor-firmware)

### Configuration

`scripts/config.json` is read by the Trezor scripts. It is gitignored and there is no template, so create it before first use:

| Key | Description |
|---|---|
| `trezor_repo` | Absolute path to your local `trezor-firmware` clone |
| `mnemonic` | BIP-39 mnemonic loaded into the emulator |
| `trezor_port` | UDP port for the emulator (default: `21324`) |
| `trezor_model` | Emulator model code (default: `T2B1`). See table below. |
| `trezor_passphrase` | `"true"` to enable passphrase entry on the emulator (default: off) |

**Supported model codes:**

| Code | Device |
|---|---|
| `T1B1` | Trezor One |
| `T2T1` | Trezor Model T |
| `T2B1` | Trezor Safe 3 *(default)* |
| `T3T1` | Trezor Safe 5 |

```json
{
  "trezor_repo": "/path/to/trezor-firmware",
  "trezor_model": "T2B1",
  "mnemonic": "word1 word2 ... word12"
}
```

---

## Bitcoin regtest node

Standalone `bitcoind` for running the ASM runner outside Docker. Requires `bitcoind` / `bitcoin-cli` in PATH. It uses port 18443, like the Docker stack, so stop the stack first (`./scripts/local-stack.sh --stop`).

### Start

```bash
./scripts/bitcoind-asm-runner.sh start
```

Starts `bitcoind` in regtest mode with RPC and ZMQ settings that match `asm-config.toml`. Safe to call if already running — exits cleanly.

### Stop / Restart / Status

```bash
./scripts/bitcoind-asm-runner.sh stop
./scripts/bitcoind-asm-runner.sh restart
./scripts/bitcoind-asm-runner.sh status
```

### Environment overrides

| Variable | Default |
|---|---|
| `ASM_RUNNER_CONFIG` | `scripts/asm-config.toml` |
| `BITCOIND_DATADIR` | `~/.bitcoin/asm-runner-regtest` |

### Mine blocks

With a Bitcoin Core wallet loaded, use this to advance the chain (e.g. reach the genesis height of 101, or confirm transactions):

```bash
bitcoin-cli -regtest -datadir="$HOME/.bitcoin/asm-runner-regtest" \
  -rpcconnect=127.0.0.1 -rpcport=18443 -rpcuser=user -rpcpassword=password \
  generatetoaddress 144 "$(bitcoin-cli -regtest -datadir="$HOME/.bitcoin/asm-runner-regtest" \
    -rpcconnect=127.0.0.1 -rpcport=18443 -rpcuser=user -rpcpassword=password getnewaddress)"
```

---

## ASM Runner

The ASM runner lives in the `asm/` git submodule (`git submodule update --init asm`). That submodule is not a member of this Cargo workspace, so build and run it with `--manifest-path asm/Cargo.toml`.

It needs a params file for your chain. `scripts/asm-params.json` is gitignored: `local-stack.sh` writes it for the Docker chain only. For the standalone node, copy `scripts/asm-params.example.json` and set `anchor.block.blkid` to the hash of block 101 (`bitcoin-cli … getblockhash 101`).

```bash
cp scripts/asm-params.example.json scripts/asm-params.standalone.json
# edit anchor.block.blkid, then:
cargo run --release --bin strata-asm-runner --manifest-path asm/Cargo.toml -- \
  --config scripts/asm-config.toml \
  --params scripts/asm-params.standalone.json
```

---

## Trezor emulator

### Start

```bash
./scripts/trezor-up.sh
```

Reads `trezor_repo` and `mnemonic` from `config.json`, then:

1. Kills any existing emulator processes
2. Starts `trezord-go` (bridge)
3. Starts the selected emulator (T2B1 by default) via `emu.py`
4. Loads the mnemonic and PIN (`1234`) into the device

#### Options

```bash
# Override the repo path without editing config.json
./scripts/trezor-up.sh /abs/path/to/trezor-firmware

# Compile firmware before starting (first run or after firmware changes)
./scripts/trezor-up.sh --build
./scripts/trezor-up.sh /abs/path/to/trezor-firmware --build

# Override the device model without editing config.json
./scripts/trezor-up.sh --model T3T1
./scripts/trezor-up.sh --model T1B1 --build
```

### Stop

```bash
./scripts/trezor-down.sh
```

Kills `trezord-go` and the emulator process.

### Logs

```
/tmp/trezord-go.log
/tmp/trezor-emu.log
```

---

## Ledger emulator (Speculos)

Requires Docker.

### Get the app binary

Download the Bitcoin app ELF for your target model from [app-bitcoin-new releases](https://github.com/LedgerHQ/app-bitcoin-new/releases):

| File | Model |
|---|---|
| `bitcoin_testnet_nanosp.elf` | Nano S+ *(recommended)* |
| `bitcoin_testnet_nanos.elf` | Nano S |
| `bitcoin_testnet_nanox.elf` | Nano X |

### Start

```bash
./scripts/ledger-up.sh ~/ledger-apps/bitcoin_testnet_nanosp.elf
# or for a different model:
./scripts/ledger-up.sh ~/ledger-apps/bitcoin_testnet_nanos.elf --model nanos
# optional BIP-39 seed (must match your dev wallet if you want the same addresses):
./scripts/ledger-up.sh ~/ledger-apps/bitcoin_testnet_nanosp.elf \
  --seed "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
```

Runs Speculos on `http://localhost:5001`.

### Configure the desktop app

Add to `desktop-app/.env`:

```
LEDGER_SPECULOS_URL=http://localhost:5001
```

Then restart `npm run tauri dev`. The Tauri backend will route all Ledger calls through the emulator instead of HID.

#### Manual vs auto approval

By default, broadcast PSBT signing on Speculos is **auto-approved** (the backend uploads `/automation` rules), so the flow runs without interaction — handy for the integration test / CI.

To observe the real on-device interaction (and exercise the frontend "Confirm on your device" prompt + the 180s timeout, just like a physical Ledger), disable it:

```
LEDGER_SPECULOS_URL=http://localhost:5001
LEDGER_SPECULOS_AUTO_APPROVE=0
```

With `LEDGER_SPECULOS_AUTO_APPROVE=0` you must approve the transaction yourself on the Speculos screen (web UI at the emulator port, or the emulated buttons).

### Physical Ledger device

Leave `LEDGER_SPECULOS_URL` commented out. Connect the device via USB, unlock it, and open the **Bitcoin Test** app (2.1.0 or later) before connecting from the desktop app. The **Bitcoin** app is for mainnet only and is rejected on regtest.

---

## Typical local dev flow

For most work, `./scripts/local-stack.sh` starts everything. The flow below runs the ASM runner outside Docker instead; stop the Docker stack first.

```bash
# 1. Start Bitcoin node
./scripts/bitcoind-asm-runner.sh start

# 2. With a Bitcoin Core wallet loaded, mine enough blocks to reach genesis height
bitcoin-cli -regtest -datadir="$HOME/.bitcoin/asm-runner-regtest" \
  -rpcconnect=127.0.0.1 -rpcport=18443 -rpcuser=user -rpcpassword=password \
  generatetoaddress 101 "$(bitcoin-cli -regtest -datadir="$HOME/.bitcoin/asm-runner-regtest" \
    -rpcconnect=127.0.0.1 -rpcport=18443 -rpcuser=user -rpcpassword=password getnewaddress)"

# 3. Start ASM Runner (params prepared as in "ASM Runner" above)
cargo run --release --bin strata-asm-runner --manifest-path asm/Cargo.toml -- \
  --config scripts/asm-config.toml \
  --params scripts/asm-params.standalone.json

# 4. (Optional) Start Trezor emulator for signing flows
./scripts/trezor-up.sh
```

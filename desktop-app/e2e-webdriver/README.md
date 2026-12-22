# Desktop WebDriver smoke (Tauri)

End-to-end UI tests for the **Strata Multisig** Tauri app using [WebdriverIO](https://webdriver.io/) and [`tauri-driver`](https://v2.tauri.app/develop/tests/webdriver/), aligned with the upstream [webdriver-example](https://github.com/tauri-apps/webdriver-example/tree/main/v2/webdriver/webdriverio).

**Platform:** Linux (and Windows) per [Tauri WebDriver](https://v2.tauri.app/develop/tests/webdriver/). macOS desktop WebDriver is not supported by this stack.

## Prerequisites

### Ubuntu / Debian (WebKit WebDriver)

Install the native driver (provides the **`WebKitWebDriver`** binary):

```bash
sudo apt update
sudo apt install -y webkit2gtk-driver
which WebKitWebDriver
```

### Rust: `tauri-driver`

```bash
cargo install tauri-driver --locked
which tauri-driver   # usually ~/.cargo/bin/tauri-driver
```

If `npm run test:e2e` cannot find it, either add `~/.cargo/bin` to your **`PATH`** or set:

```bash
export TAURI_DRIVER_PATH="$HOME/.cargo/bin/tauri-driver"
```

| Requirement                 | Notes                                                                                                                    |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `WebKitWebDriver` on `PATH` | `which WebKitWebDriver` — often package **`webkit2gtk-driver`** (Debian/Ubuntu)                                          |
| `tauri-driver`              | `cargo install tauri-driver --locked`                                                                                    |
| Node 18+                    | `npm` in this directory                                                                                                  |
| Graphical session           | Run from your desktop session (not SSH-only without display)                                                             |
| **Real backend stack**      | bitcoind regtest, electrs (Admin Wallet Electrum sync), `strata-asm-runner`, orchestrator, Postgres — same as manual E2E |
| **Env files**               | `orchestrator-be/.env`, `desktop-app/.env` must point RPC/asm/orchestrator at your running services                      |

### Secret custody (Wave 2 Decision #2)

| Variable                        | When                                                                                                                                                                                                                               |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ADMIN_WALLET_REGTEST_MNEMONIC` | **Removed (Phase 3.7c).** Do not set in `.env`. E2E flows must log in via Palabras so `wallet_session_init` binds the session mnemonic.                                                                                            |
| `ALLOW_DEV_MNEMONIC_SIGNING=1`  | **No longer gates broadcast** (R1.1 — capability is per-signer via `allowed_on(network)`). Only needed to expose the mnemonic-login signing IPC in **release** builds; debug builds (`npm run tauri dev`) enable it automatically. |

See `docs/specs/secret-custody-wave2.md` (Track A) for full policy.

### Admin Wallet pre-funding (required for broadcast spec)

From Phase 3.6, the commit transaction is always funded from the Admin Wallet (BDK) — there is no fallback to node-wallet `sendtoaddress`. Before "Confirm & Broadcast", the Admin Wallet external address (`m/86'/0'/73'/0/0`) must hold spendable regtest UTXOs.

The `proposal-broadcast-quorum` spec handles this automatically: it calls `fundAdminWallet()` (`test/helpers/fund-admin-wallet.mjs`) after prepare-broadcast, which reads the Admin Wallet address from the broadcast screen's **Funding Source** card (`data-testid="e2e-admin-wallet-funding-address"`) and funds it from the `asm-runner` wallet via `bitcoin-cli -rpcwallet=asm-runner sendtoaddress` + `generatetoaddress` — the same wallet-scoped path used by `mine-regtest-blocks.mjs` and `runtests/mine-blocks.sh`.

No manual funding step is required as long as the regtest stack (`runtests/env.sh` + `asm-runner` wallet) is running.

## Build the app under test

The WebDriver suite runs **`npm run tauri build -- --debug --no-bundle`** from **`desktop-app/`** on each run (unless **`SKIP_E2E_BUILD=1`**) so the Vite bundle is rebuilt and embedded in the binary. Plain **`cargo build -p desktop-app`** can leave an **out-of-date embedded UI** (e.g. missing new `data-testid` attributes).

If you use **`SKIP_E2E_BUILD=1`**, run a full Tauri debug build yourself after any frontend change:

```bash
cd desktop-app
npm run tauri build -- --debug --no-bundle
```

Binary output: **`target/debug/desktop-app`** (workspace root).

## Run tests

Specs are **not** all run by default: `npm run test:e2e` runs only the wallet smoke spec. Run other flows **one at a time** with the scripts below (they each trigger a Tauri build unless `SKIP_E2E_BUILD=1`).

```bash
cd desktop-app/e2e-webdriver
npm install
npm run test:e2e                    # wallet smoke only (canonical Admin ID)
npm run test:e2e:all                # every *.e2e.js spec in one run (discouraged for heavy flows)
npm run test:e2e:wallet-smoke       # same as default test:e2e
npm run test:e2e:proposal-add-signer   # create signer-update proposal (canonical Admin ID)
npm run test:e2e:proposal-co-sign-mnemonic # second signer (cosign mnemonic, same canonical path)
npm run test:e2e:proposal-broadcast-quorum # broadcast first quorum-ready proposal (manual step 3)
npm run test:e2e:defcon-1-create    # Security Council session: Defcon 1 form, five signing lines, type-to-confirm gate
npm run test:e2e:admin-wallet-panel # admin wallet panel lifecycle (fund, sync, unconfirmed balance)
npm run test:e2e:fee-bump           # wallet funding and confirmed balance
```

Skip the automatic Tauri build (if you already ran `npm run tauri build -- --debug --no-bundle`):

```bash
SKIP_E2E_BUILD=1 npm run test:e2e
SKIP_E2E_BUILD=1 npm run test:e2e:proposal-add-signer
SKIP_E2E_BUILD=1 npm run test:e2e:proposal-co-sign-mnemonic
SKIP_E2E_BUILD=1 npm run test:e2e:proposal-broadcast-quorum
```

### Manual three-step: create → co-sign → broadcast

1. **`npm run test:e2e:proposal-add-signer`** — demo mnemonic; creates and signs the draft.
2. **`npm run test:e2e:proposal-co-sign-mnemonic`** — cosign mnemonic (`DEMO_MNEMONIC_COSIGN`); signs the pending proposal for quorum.
3. **`npm run test:e2e:proposal-broadcast-quorum`** — demo mnemonic again; opens the first **Broadcast** in **Quorum reached**, runs **Prepare broadcast** then **Confirm & Broadcast**, and waits for **Proposal enacted onchain** (`e2e-broadcast-done-banner`). Requires Bitcoin RPC / operator env vars in **`desktop-app/.env`** (see `use-broadcast-proposal`).

Broadcast uses the **first** `e2e-proposal-broadcast-button` in **Quorum reached**.

## What the tests do

### [`test/specs/wallet-smoke.e2e.js`](test/specs/wallet-smoke.e2e.js)

Shared steps live in [`test/helpers/login-mnemonic.mjs`](test/helpers/login-mnemonic.mjs). The smoke spec:

1. Fills the mnemonic textarea (demo regtest phrase).
2. Clicks **Palabras** then **Connect with words**.
3. Confirms authority step and **Select ->**.
4. Clicks **Authenticate with Trezor** (label is Trezor-specific; button has `data-testid="e2e-authenticate-submit"`).
5. Waits until the window URL contains **`/proposals`**.

### [`test/specs/proposal-add-signer.e2e.js`](test/specs/proposal-add-signer.e2e.js)

After the same login helper, clicks **Create proposal** on the dashboard (client-side route to **`/proposals/create`** — avoid `browser.url(…/proposals/create)` in Tauri builds: the custom protocol has no SPA fallback and returns “asset not found”). Then keeps **Signer update**, sets a title, adds compressed pubkey **`03dd6d7…427c`** via **+ Add**, opens **Preview and Create**, then **Sign and Create Proposal**, and waits for the **Signature collected** success panel (`data-testid="e2e-proposal-signature-success"`).

### [`test/specs/proposal-co-sign-mnemonic.e2e.js`](test/specs/proposal-co-sign-mnemonic.e2e.js)

After login with **`DEMO_MNEMONIC_COSIGN`** (second seed at the same canonical Admin path, present in asm-params `keys[1]`), clicks **Sign** on the first pending proposal and submits the second signature.

### [`test/specs/proposal-broadcast-quorum.e2e.js`](test/specs/proposal-broadcast-quorum.e2e.js)

Canonical Admin ID session after login; clicks the first **Broadcast** in **Quorum reached**, **Prepare broadcast**, **Confirm & Broadcast**, then waits for **`e2e-broadcast-done-banner`**. Needs regtest bitcoind + broadcast env in **`desktop-app/.env`** (RPC, mnemonic, magic bytes, ASM URL — see `desktop-app/.env.example`) and a **pre-funded Admin Wallet external address** (see "Admin Wallet pre-funding").

### [`test/specs/admin-wallet-panel.e2e.js`](test/specs/admin-wallet-panel.e2e.js)

Full wallet panel lifecycle: login → open wallet panel → fund receive address → sync → validate confirmed balance → send unconfirmed BTC → validate unconfirmed balance appears → mine → confirm → validate balance resolution. Validates the wallet sync and balance tracking flows.

### [`test/specs/fee-bump.e2e.js`](test/specs/fee-bump.e2e.js)

Opens the Admin Wallet, funds the receive address, mines two blocks, and checks that the confirmed balance increased.

Selectors use `data-testid` attributes on the React side (`e2e-*`).

## Device QA specs (`*.qa.js`) — run by hand, never in CI

Two specs need a real Trezor emulator and drive its keypad over the debug link, so they are
named `*.qa.js` and fall outside the `**/*.e2e.js` glob that `test:e2e:all` uses. They exist to
be re-runnable evidence for #448, not to gate merges.

Both need the dockerised emulator (see the notes kept alongside it, outside this repo) and each
needs the device in a specific state, which the spec cannot set for you:

| Script                             | Device state needed     | Proves                                                                             |
| ---------------------------------- | ----------------------- | ---------------------------------------------------------------------------------- |
| `npm run qa:trezor-wallet-choice`  | passphrase **enabled**  | "Connect wallet" and "Enter passphrase on Trezor" open **different** wallets       |
| `npm run qa:trezor-hidden-refused` | passphrase **disabled** | asking for a hidden wallet is refused, not silently answered with the standard one |

Screenshots land in `issues/evidence/g5-448-b6-*.png`.

**Check the device state before blaming the app.** Toggling the passphrase does not always take
effect on a container restart; if it did not, a hidden-wallet connect puts the keypad up and the
spec waits forever on a refusal that will never come. Read `passphrase_protection` off the live
device first.

**Safe 7 (T3W1).** The same specs (`qa:login-trezor`, `qa:certificate-trezor` and the two above) run
against `up.sh --model T3W1 --wipe`. A Safe 7 speaks THP and pairs the first time the app connects
to it in a run. It asks to allow this computer, then shows a 6-digit code that the signer types into
the app. `test/helpers/trezor-pairing.mjs` plays that signer: it confirms the dialog, reads the code
over the debug link and types it. On a Safe 3, which never pairs, it only waits.
`npm run qa:trezor-pairing` covers a wrong code, then a successful pairing. The T3W1 emulator only
starts from a wiped profile, so toggle its passphrase with `--wipe --passphrase` /
`--wipe --no-passphrase`.

## Troubleshooting

| Symptom                         | Likely fix                                                                                                                                                                                                                                                                                                                                                                                          |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tauri-driver` not found        | `cargo install tauri-driver --locked` or set **`TAURI_DRIVER_PATH`** to the binary                                                                                                                                                                                                                                                                                                                  |
| Cannot connect to WebDriver     | Install/start **`WebKitWebDriver`**; confirm nothing else uses port **4444**                                                                                                                                                                                                                                                                                                                        |
| Binary not found                | From `desktop-app/`: `npm run tauri build -- --debug --no-bundle`                                                                                                                                                                                                                                                                                                                                   |
| Test hangs at connect           | Stack not running (ASM/orchestrator), or wrong `.env` URLs                                                                                                                                                                                                                                                                                                                                          |
| Broadcast spec fails at prepare | Check **`desktop-app/.env`** (Tauri process): `BITCOIN_RPC_*`, `BITCOIN_MAGIC_BYTES_HEX`, `STRATA_ADMIN_STATE_RPC_URL`, `BITCOIN_NETWORK` — see `desktop-app/.env.example`. Confirm mnemonic login ran (`wallet_session_init`) on regtest/testnet (the mnemonic signer is rejected on mainnet). Also ensure the Admin Wallet external address is pre-funded (see "Admin Wallet pre-funding" above). |

## Further reading

- [Tauri v2 — WebdriverIO example](https://v2.tauri.app/develop/tests/webdriver/example/webdriverio/)
- [Tauri v2 — WebDriver overview](https://v2.tauri.app/develop/tests/webdriver/)

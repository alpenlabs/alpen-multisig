# Local Dev Smoke Test Guide

> **Who this is for:** anyone — even with zero experience — who wants to try the Strata Multisig
> app **end-to-end on their own machine**. You do **not** need to know Bitcoin, Rust, or the
> Strata protocol. You run a few commands that build the app and start a private test network for
> it to talk to.
>
> **What you'll do:** start a private throwaway test network on your computer, build the app,
> and complete one full governance action — create a proposal, sign it with two signers, send it,
> and see it enacted.
>
> **Time:** ~30–60 min the first time (mostly your computer downloading and building), a few
> minutes after that.

**There is almost nothing to configure.** A helper script starts every service for you, and the app
already points at your local test network by default.

For other topics see: [Setup Guide](./setup-guide.md), [Architecture Overview](./architecture-overview.md),
[API Reference](./api-reference.md), and the [Hardware Wallet Compatibility Matrix](./hardware-wallet-matrix.md).
This document is the single detailed walkthrough for trying the app locally.

---

## Table of contents

1. [Install the tools (once)](#1-install-the-tools-once)
2. [Start the local test network](#2-start-the-local-test-network)
3. [Check everything is healthy](#3-check-everything-is-healthy)
4. [Build and open the app](#4-build-and-open-the-app)
5. [Run the smoke test](#5-run-the-smoke-test)
6. [Shut everything down](#6-shut-everything-down)
7. [Troubleshooting](#7-troubleshooting)
8. [Quick reference](#8-quick-reference)
9. [Optional: Colima instead of Docker Desktop](#9-optional-colima-instead-of-docker-desktop)

---

## 1. Install the tools (once)

You need a **Linux** or **macOS** machine with a graphical desktop. (The app has no Windows
build.)

The test network runs in Docker. The app is built with Rust and Node.js. Install each item below,
then run its **Verify** line; if it prints a version, you're good.

| Tool | What it's for | Install | Verify |
|---|---|---|---|
| **Docker** + Compose v2 | Runs the local test network | <https://docs.docker.com/get-docker/> | `docker compose version` and `docker ps` (must not error) |
| **Git** | Downloads the network scripts | your OS package manager | `git --version` |
| **curl** + **jq** | Used by the helper script | `sudo apt install jq` / `brew install jq` | `jq --version` |
| **Rust** (rustup) | Builds the app. It picks the right Rust version by itself | <https://rustup.rs> | `rustup --version` |
| **Node.js** 22.23.4 | Builds the app's screens | <https://nodejs.org/en/download> | `node --version` |

The app also needs system libraries:

- **macOS:** `xcode-select --install`
- **Linux (Ubuntu/Debian):**

  ```bash
  sudo apt update && sudo apt install -y libwebkit2gtk-4.1-dev build-essential curl wget file \
    pkg-config libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libudev-dev \
    libusb-1.0-0-dev
  ```

**Two notes:**

- **Make sure Docker is actually running** before you start (on macOS, open Docker Desktop, or see
  [Optional: Colima instead of Docker Desktop](#9-optional-colima-instead-of-docker-desktop)).
  `docker ps` should print a table header with no error.
- **You need access to the private `asm` component.** It comes with your Alpen Labs GitHub account
  over SSH — if you can open <https://github.com/alpenlabs/asm> while logged in, you're set.
  (Set up SSH if needed: <https://docs.github.com/en/authentication/connecting-to-github-with-ssh>.)

---

## 2. Start the local test network

The app needs a private Bitcoin test network and a few supporting services to talk to. One script
starts them all. First, download the scripts (the `asm` component comes along via
`--recurse-submodules`):

```bash
git clone --recurse-submodules https://github.com/alpenlabs/alpen-multisig.git
cd alpen-multisig
```

Then start everything. **The first run can take 10–20 minutes while it downloads and builds the
services — that's normal.**

```bash
./scripts/local-stack.sh
```

**What you should see:** progress sections ending with `=== stack is up ===` and a status table
where services show `✅ healthy` or `✅ running`. When it finishes, the services keep running in
the background and you get your terminal back.

> Run every command in this guide from this `alpen-multisig` folder.
> Did you run the test network before? Start it with `./scripts/local-stack.sh --clean` instead. It
> wipes the old test data and starts fresh.

---

## 3. Check everything is healthy

Before opening the app, confirm every service is up:

```bash
./scripts/local-stack.sh --status
```

**What you should see** — every service healthy:

```
  bitcoin              ✅ healthy   (:18443)
  electrs              ✅ healthy   (:60401)
  asm                  ✅ healthy   (:8080)
  postgres             ✅ healthy   (:5432)
  orchestrator         ✅ healthy   (:3000)
  regtest-dev-api      ✅ healthy   (:3001)
```

If anything shows `🔄 starting`, wait a minute and run it again — the `asm` service can take a
little while on first boot.

---

## 4. Build and open the app

> **⚠️ Never use this build with real funds.** It is a debug build, which offers signing with a seed
> phrase (the **Mnemonic** option). Released apps hide that option.

Use the app and the test network from the same branch. An app from the releases page does not work
with this test network.

Build the app. **The first build can take a while — that's normal.**

```bash
npm ci
npm run tauri --workspace desktop-app -- build --debug --no-bundle
```

Then start it:

```bash
./target/debug/desktop-app
```

**What you should see:** the app opens on the connect screen. The terminal stays busy while the app
runs. Use a **second terminal**, in the same folder, for the other commands in this guide.

### Check the connection

Settings from an earlier run can interfere with the smoke test.

1. Click the gear button in the top‑right corner of the app. The **Node connection** dialog opens.
2. Under **Node source**, select **Local node**.
3. Make sure the **Orchestrator URL** field is empty.
4. Click **Save**. The app checks the connection and closes the dialog.
5. Click the gear button again.

**What you should see:** under **Connection status**, all four lines say **connected**:

```
Strata RPC (http://127.0.0.1:8080): connected
Bitcoin RPC (http://127.0.0.1:18443): connected
Electrum indexer (tcp://127.0.0.1:60401): connected
Orchestrator (http://127.0.0.1:3000/api/v1): connected
```

---

## 5. Run the smoke test

You'll act as **two signers** in turn, using two built‑in test seed phrases that the local network
already recognizes as administrators. This action needs **2 signatures**, so you sign once as each,
then send.

> **Copy these exactly** — they differ only in the **last word**:
>
> - **Signer 1:** `multiply toss magic exclude crawl obey garden black apart room village neglect`
> - **Signer 2:** `multiply toss magic exclude crawl obey garden black apart room village absent`
>
> These are **test‑only** phrases for the local fake network. Never use them with real funds.

### Step 1 — Connect as Signer 1

1. On the connect screen, click **Mnemonic** and replace the words in the text box with
   **Signer 1**'s phrase.
2. Click **Connect with mnemonic**.
3. On **Select multisig**, wait until **Strata Administrator** shows an **Available** badge (the
   app is checking your signer on‑chain — a few seconds). Select it and click **Select ->**.
4. On **Authenticate session**, click **Authenticate with Software Wallet**.

**You should see:** the **Proposals** screen (empty on a fresh start).

### Step 2 — Create a proposal

1. Click **Create proposal**.
2. Choose the **Signer update** card.
3. Paste this test Admin ID and click **+ Add** — it should appear in the list:

   ```
   bcrt1q86edcefehpvevtaaqm8acjtxkakj04nska9c5y
   ```

   The form takes an Admin ID (a P2WPKH address), not a public key.

4. Click **Preview and Create**, then on the review screen click **Sign and Create Proposal**.

**You should see:** **Signature collected**. Click **Continue →** to return to the proposals screen.
It lists **Proposal #1 - Signer update** with **1 / 2 signed**.

### Step 3 — Sign as Signer 2

The app keeps proposals in memory only. Restarting it shows that Signer 2 really gets the proposal
from the orchestrator, as on a second computer.

1. Wait one minute. The app is uploading the proposal to the orchestrator, and does not show when it
   is done. If a red message appears, wait until it is gone. The app tries again every 15 seconds.
2. Quit the app, then start it again with `./target/debug/desktop-app`.
3. Repeat **Step 1**, but paste **Signer 2**'s phrase.

   **You should see:** the proposal from Step 2 within about 15 seconds.
4. On the proposal, click **Sign**, then click **Sign with Software Wallet**.

**You should see:** the **Quorum reached** dialog offers **Send** and **Later**. Choose
**Later** to return to the proposals screen, where the proposal now has a **Send** button.

### Step 4 — Send it

Sending needs a tiny amount of test coins for fees. Fund the wallet first: with an empty wallet,
the **Send proposal** screen shows **Insufficient funds** and no **Send** button.

> **Prefer buttons over the terminal?** Open **`faucet-ui/index.html`** (double‑click it, or
> open the file in your browser) for a small page with **Send BTC** and **Mine** buttons —
> it does the same as the `--fund` and `--mine` commands below, and also lists the test seed
> phrases and their roles. Keep the local network running while you use it.
> **Mine** starts with 5 blocks filled in: enter the number from the step before you click it.

1. At the top of the app, click the button that starts with **Session ·**. The **Admin Wallet** panel
   opens.
2. Under **Receive address**, copy the address (`bcrt1...`).
3. In the second terminal, give that address test coins — replace `<ADDRESS>`:

   ```bash
   ./scripts/local-stack.sh --fund <ADDRESS> 1
   ```

   Expected: it prints `TXID:`, `Block:`, and `Done.`
4. Back in the panel, click **Refresh**. Wait until the balance is no longer 0, then close the panel.
5. On the proposal, click **Send**. The **Send proposal** screen opens.
6. On that screen, click **Send**. No device prompt appears, because you sign with a seed phrase.

**You should see:** a **Sent** box with a **Commit TXID** and a **Reveal TXID**.

### Step 5 — Mine until it is enacted

> **⚠️ Keep the app open and mine exactly as described.** If the app misses the block that enacts
> the proposal, it first shows **Outcome unknown** and then reads old states from the ASM node to
> find the outcome. **Enacted, unverified** means that the outcome came from the coordinator
> instead.

The network takes 30 blocks to enact this proposal. After each command, the app needs up to 15
seconds to update.

1. In the app, click **Back to bundle**, then click **Proposals** at the top of the page.
2. In the second terminal, mine the block that confirms the proposal:

   ```bash
   ./scripts/local-stack.sh --mine 1
   ```

   **You should see:** the proposal changes to **Awaiting enactment** and shows
   **Activation in block … · current block …**. The two numbers are 30 apart.
3. Mine up to one block before activation:

   ```bash
   ./scripts/local-stack.sh --mine 29
   ```

   **Wait until** the two numbers in the app are 1 apart.
4. Mine the block that enacts the proposal:

   ```bash
   ./scripts/local-stack.sh --mine 1
   ```

5. Wait until the proposal disappears from **In progress**, then click **Past**.

**✅ Done looks like:** the proposal is listed under **Past** and shows **Enacted**.
That's a full end‑to‑end success — your governance action took effect on your local network.

> To try a hardware signer, see the
> [Hardware Wallet Compatibility Matrix](./hardware-wallet-matrix.md).

---

## 6. Shut everything down

1. Close the app window.
2. Stop the services: `./scripts/local-stack.sh --stop`

To start over with a fresh network later, run `./scripts/local-stack.sh --clean`. It wipes the test
data and starts the services again.

---

## 7. Troubleshooting

| Symptom | Fix |
|---|---|
| `Cannot connect to the Docker daemon` | Start Docker (Docker Desktop on macOS, or `colima start` if you use [Colima](#9-optional-colima-instead-of-docker-desktop); `sudo systemctl start docker` on Linux), then re‑check with `docker ps`. |
| With Colima, the build stops with `exit code: 137`, `Killed` or `SIGKILL` | Colima's virtual machine ran out of memory (by default it has 2 CPUs and 2 GiB). Give it more, then start the network again: `colima stop`, then `colima start --cpus 4 --memory 6`. Colima remembers the size, so a plain `colima start` keeps it from then on. |
| `asm submodule not populated` / `MISSING` | Run `git submodule update --init asm`. If it's a permission error, set up GitHub SSH access. |
| **"port already in use"** on startup | Something else uses a needed port (`18443`, `60401`, `8080`, `3000`, `3001`). Find it with `lsof -i :3000` (swap the port) and stop it — or clear a previous run with `./scripts/local-stack.sh --stop`. |
| A service shows `🔄 starting` or `❌` | Wait a minute and re‑run `--status`. Still failing? View logs: `docker compose -f staging/docker-compose.local.yml logs <service>` (e.g. `asm`). |
| **Mnemonic** option missing on the connect screen | You opened a released app. Start the one you built: `./target/debug/desktop-app` ([section 4](#4-build-and-open-the-app)). |
| **Strata Administrator** never turns **Available** at login | The network needs a block: `./scripts/local-stack.sh --mine 1`, then retry the login. |
| Wallet balance stays **0** after funding | `--fund` already mines a block. Click **Refresh** in the Admin Wallet panel and wait for the balance. |
| **Send proposal** shows **Insufficient funds** | The connected signer's wallet is empty. Fund it as in [Step 4](#step-4--send-it). Each signer has their own wallet. |
| **Send** on the **Send proposal** screen stays disabled | Click **Refresh** in the Admin Wallet panel and wait for it to finish. |
| The proposal does not change after sending | Mine a block with `./scripts/local-stack.sh --mine 1` and wait 15 seconds. Do not send it again. |
| The proposal shows **Outcome unknown** | The app was closed, or several blocks were mined at once around activation. The app looks up the outcome in the ASM node. Wait 15 seconds. If the status stays, check the **asm** and **electrs** services with `./scripts/local-stack.sh --status`. To repeat the test, quit the app, run `./scripts/local-stack.sh --clean` and start at [section 5](#5-run-the-smoke-test). |
| The proposal shows **Enacted, unverified** | The app could not read old states from the ASM node and used the outcome from the coordinator. Check the **asm** and **electrs** services with `./scripts/local-stack.sh --status`. If their calls failed, the app tries again every 15 seconds and removes **unverified** once they answer. |
| Signer 2 does not see the proposal | The app was closed before it uploaded the proposal. Create it again as Signer 1 and wait one minute before you quit. |
| App can't reach the network | Before sign-in, open **Node connection** with the header gear, select **Local node**, make sure **Orchestrator URL** is empty, and save. Re‑check the stack with `./scripts/local-stack.sh --status`. |
| Ledger: **"The Bitcoin app is open, but this network … needs the Bitcoin Test app"** | Local runs on a test network, so a Ledger must use the **Bitcoin Test** app (2.1.0 or later), not the Bitcoin app. Install it from Ledger Live after enabling **Settings → Experimental features → Developer mode**, open it on the device, and connect again. The Bitcoin app is for mainnet only. |
| The app does not build or open, with an error about a missing library such as `libwebkit2gtk` | Install the system libraries from [section 1](#1-install-the-tools-once) and try again. |

**Still stuck?** Open an issue at <https://github.com/alpenlabs/alpen-multisig/issues>.

---

## 8. Quick reference

**Start the app:** `./target/debug/desktop-app` (build it first — see
[section 4](#4-build-and-open-the-app)).

**Test seed phrases (local network only):**

- Signer 1: `multiply toss magic exclude crawl obey garden black apart room village neglect`
- Signer 2: `multiply toss magic exclude crawl obey garden black apart room village absent`

**Test Admin ID (for the proposal):**

```
bcrt1q86edcefehpvevtaaqm8acjtxkakj04nska9c5y
```

**Network commands (run from the repository root):**

| Goal | Command |
|---|---|
| Start the network | `./scripts/local-stack.sh` |
| Check health | `./scripts/local-stack.sh --status` |
| Mine 1 block | `./scripts/local-stack.sh --mine 1` |
| Fund an address | `./scripts/local-stack.sh --fund <ADDRESS> 1` |
| Stop everything | `./scripts/local-stack.sh --stop` |
| Wipe the test data and start again | `./scripts/local-stack.sh --clean` |

> **Tip:** instead of the `--fund` and `--mine` commands, you can open **`faucet-ui/index.html`**
> in your browser for clickable **Send BTC** and **Mine** buttons (it also lists the test
> seed phrases and roles).

---

## 9. Optional: Colima instead of Docker Desktop

On macOS, you can run the test network with [Colima](https://github.com/abiosoft/colima) and the
Homebrew Docker tools instead of Docker Desktop.

**Skip Docker in [section 1](#1-install-the-tools-once). Do the following instead.**

1. Install the tools:

   ```bash
   brew install colima docker docker-compose docker-buildx jq
   ```

2. Tell Docker where Homebrew puts its plugins. The commands below create `~/.docker/config.json`
   if it doesn't already exist and add a `cliPluginsExtraDirs` entry to it.

   ```bash
   mkdir -p ~/.docker
   plugins="$(brew --prefix)/lib/docker/cli-plugins"
   if [ -f ~/.docker/config.json ]; then
     jq --arg dir "$plugins" '.cliPluginsExtraDirs = ((.cliPluginsExtraDirs // []) + [$dir] | unique)' \
       ~/.docker/config.json > ~/.docker/config.json.new && mv ~/.docker/config.json.new ~/.docker/config.json
   else
     jq -n --arg dir "$plugins" '{cliPluginsExtraDirs: [$dir]}' > ~/.docker/config.json
   fi
   ```

3. Check that Docker finds both plugins. Each command prints a version:

   ```bash
   docker buildx version
   docker compose version
   ```

4. Start Colima. Use this instead of opening Docker Desktop:

   ```bash
   colima start
   ```

5. Verify that everything works:

   ```bash
   colima status
   docker ps
   ```

   `colima status` should print `colima is running`. `docker ps` should print a table header
   (`CONTAINER ID   IMAGE   COMMAND ...`) with no error.

Complete the remaining items in [section 1](#1-install-the-tools-once) and continue with
[section 2](#2-start-the-local-test-network).

For shutdown, run `colima stop` after [section 6](#6-shut-everything-down).

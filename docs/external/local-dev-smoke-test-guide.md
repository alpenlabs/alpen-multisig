> **Outdated** — ASM send progress, confirmation and troubleshooting. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Local Dev Smoke Test Guide

> **Who this is for:** anyone — even with zero experience — who wants to try the Strata Multisig
> app **end-to-end on their own machine**. You do **not** need to know Bitcoin, Rust, or the
> Strata protocol, and **you don't build anything** — you download the ready‑made app from GitHub
> and run a few simple commands to start a private test network for it to talk to.
>
> **What you'll do:** start a private throwaway test network on your computer, install the app
> from the latest release, and complete one full governance action — create a proposal, sign it
> with two signers, and broadcast it.
>
> **Time:** ~20–40 min the first time (mostly your computer downloading and starting the test
> network), a few minutes after that.

**There is almost nothing to configure.** A helper script starts every service for you, the app
comes pre‑built from the releases page, and it already points at your local test network by
default. You start the network, open the app, and click through it.

For other topics see: [Setup Guide](./setup-guide.md), [Architecture Overview](./architecture-overview.md),
[API Reference](./api-reference.md), and the [Hardware Wallet Compatibility Matrix](./hardware-wallet-matrix.md).
This document is the single detailed walkthrough for trying the app locally.

---

## Table of contents

1. [Install the tools (once)](#1-install-the-tools-once)
2. [Start the local test network](#2-start-the-local-test-network)
3. [Check everything is healthy](#3-check-everything-is-healthy)
4. [Download and open the app](#4-download-and-open-the-app)
5. [Run the smoke test](#5-run-the-smoke-test)
6. [Shut everything down](#6-shut-everything-down)
7. [Troubleshooting](#7-troubleshooting)
8. [Quick reference](#8-quick-reference)
9. [Optional: Colima instead of Docker Desktop](#9-optional-colima-instead-of-docker-desktop)

---

## 1. Install the tools (once)

You need a **Linux** or **macOS** machine with a graphical desktop. (The app has no Windows
build in this release.)

The test network runs in Docker — that's the only heavy tool. Install each item below, then run
its **Verify** line; if it prints a version, you're good.

| Tool | What it's for | Install | Verify |
|---|---|---|---|
| **Docker** + Compose v2 | Runs the local test network | <https://docs.docker.com/get-docker/> | `docker compose version` and `docker ps` (must not error) |
| **Git** | Downloads the network scripts | your OS package manager | `git --version` |
| **curl** + **jq** | Used by the helper script | `sudo apt install jq` / `brew install jq` | `jq --version` |

**Two notes:**

- **Make sure Docker is actually running** before you start (on macOS, open Docker Desktop, or see
  [Optional: Colima instead of Docker Desktop](#9-optional-colima-instead-of-docker-desktop)).
  `docker ps` should print a table header with no error.
- **You need access to the private `asm` component.** It comes with your Alpen Labs GitHub account
  over SSH — if you can open <https://github.com/alpenlabs/asm> while logged in, you're set.
  (Set up SSH if needed: <https://docs.github.com/en/authentication/connecting-to-github-with-ssh>.)

> Note: you do **not** need Rust, Node, or any build tools — the app is downloaded ready to run.

---

## 2. Start the local test network

The app needs a private Bitcoin test network and a few supporting services to talk to. One script
starts them all. First, download the scripts (the `asm` component comes along via
`--recurse-submodules`):

```bash
git clone --branch main --recurse-submodules https://github.com/alpenlabs/alpen-multisig.git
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
> Want a clean slate later? `./scripts/local-stack.sh --clean` wipes the test data and starts fresh.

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

## 4. Download and open the app

Go to the releases page and open the **latest** release:

**<https://github.com/alpenlabs/alpen-multisig/releases/latest>**

Under **Assets**, download the file for your system, then open it:

| Your system | Download | Open it |
|---|---|---|
| **Linux (AppImage)** | `Strata.Multisig_*_amd64.AppImage` (ARM: `_aarch64.AppImage`) | `chmod +x Strata.Multisig_*_amd64.AppImage` then `./Strata.Multisig_*_amd64.AppImage` |
| **Linux (Ubuntu/Debian)** | `Strata.Multisig_*_amd64.deb` (ARM: `_arm64.deb`) | `sudo apt install ./Strata.Multisig_*_amd64.deb`, then launch **Strata Multisig** from your apps menu |
| **Linux (Fedora/RHEL)** | `Strata.Multisig-*.x86_64.rpm` (ARM: `.aarch64.rpm`) | `sudo dnf install ./Strata.Multisig-*.x86_64.rpm`, then launch **Strata Multisig** |
| **macOS (Apple Silicon)** | `Strata.Multisig_*_aarch64.dmg` | Open the `.dmg`, drag the app to **Applications**, then open it. First time: right‑click the app → **Open** to get past the security prompt. |

**What you should see:** the app opens on the welcome / connect screen. It already points at the
local test network you started — no configuration needed.

> **Optional but recommended:** verify the download is authentic before running it. The release
> includes `SHA256SUMS` and, when configured, a detached signature — see [Verifying a Release](./verifying-releases.md).
>
> If the app ever can't reach the network, click the gear on the header's network indicator before sign-in to open **Node connection**. Confirm
> the connection mode is **Local node** (the default).

> **⚠️ Important — this walkthrough needs Mnemonic mode.** The **Mnemonic** option on the connect
> screen is a **development-only** feature. It is **hidden** when you open the app the normal way
> (apps menu, Finder, file manager, double‑click). It only appears when the app is started **from a
> terminal** with `ALLOW_DEV_MNEMONIC_SIGNING=1` set. If you don't see a **Mnemonic** tab on the
> connect screen, close the app and relaunch it with the command for your system:
>
> **Linux (AppImage):**
>
> ```bash
> ALLOW_DEV_MNEMONIC_SIGNING=1 ./Strata.Multisig_*_amd64.AppImage
> ```
>
> **Linux (`.deb` / `.rpm` install):**
>
> ```bash
> ALLOW_DEV_MNEMONIC_SIGNING=1 desktop-app
> ```
>
> **macOS:**
>
> ```bash
> ALLOW_DEV_MNEMONIC_SIGNING=1 "/Applications/Strata Multisig.app/Contents/MacOS/desktop-app"
> ```
>
> Never set this flag on a machine that handles real funds — it exposes seed‑phrase signing, which
> is intended only for local testing.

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
then broadcast.

> **Copy these exactly** — they differ only in the **last word**:
>
> - **Signer 1:** `multiply toss magic exclude crawl obey garden black apart room village neglect`
> - **Signer 2:** `multiply toss magic exclude crawl obey garden black apart room village absent`
>
> These are **test‑only** phrases for the local fake network. Never use them with real funds.

### Step 1 — Connect as Signer 1

1. On the connect screen, choose the seed‑phrase option (labeled **"Mnemonic" / words**) and paste
   **Signer 1**'s phrase. Don't see that option? The app wasn't started from a terminal with
   `ALLOW_DEV_MNEMONIC_SIGNING=1` — see the note at the end of [section 4](#4-download-and-open-the-app).
2. Confirm to connect.
3. On **Select multisig**, wait until **Strata Administrator** shows an **Available** badge (the
   app is checking your signer on‑chain — a few seconds). Select it and click **Continue**.
4. On **Authenticate session**, click the authenticate button.

**You should see:** the **Proposals** screen (empty on a fresh start).

### Step 2 — Create a proposal

1. Click **Create proposal**.
2. Choose the **Signer update** card.
3. Enter a **title** (e.g. `Smoke test`).
4. Paste this test Admin ID and click **Add** — it should appear in the list:

   ```
   bcrt1q86edcefehpvevtaaqm8acjtxkakj04nska9c5y
   ```

   The form takes an Admin ID (a P2WPKH address), not a public key.

5. Click **Preview and Create**, then on the review screen click **Sign and Create Proposal**.

**You should see:** **Signature collected**. Click **Continue →** to return to the proposals screen. The proposal now has **1 of 2** signatures.

### Step 3 — Sign as Signer 2

1. **Disconnect** (control in the screen header).
2. Repeat **Step 1**, but paste **Signer 2**'s phrase.
3. Open the pending proposal, click **Sign**, then click **Sign with Software Wallet**.

**You should see:** the **Quorum reached** dialog offers **Broadcast now** and **Later**. Choose **Later** to return to the dashboard, where the approved proposal has a **Send** button.

### Step 4 — Send it

Sending needs a tiny amount of test coins for fees. You'll fund the wallet, then send.

> **Prefer buttons over the terminal?** Open **`faucet-ui/index.html`** (double‑click it, or
> open the file in your browser) for a small page with **Send BTC** and **Mine Blocks** buttons —
> it does the same as the `--fund` and `--mine` commands below, and also lists the test seed
> phrases and their roles. Keep the local network running while you use it.

1. Click **Send**. The **Send proposal** screen opens. Under **Funding Source**, it shows the
   **Admin wallet** address (`bcrt1...`). Use the copy button beside it.
2. In a **second terminal** (keep the app running), give that address test coins — replace
   `<ADDRESS>`:

   ```bash
   ./scripts/local-stack.sh --fund <ADDRESS> 1
   ```

   Expected: it prints `TXID:`, `Block:`, and `Done.`
3. Back in the app, open the **wallet panel**, click **Refresh**, wait for it to finish, and close the
   panel.
4. The **Confirm & Send** button becomes enabled — click it.
5. A progress view shows **Commit → Reveal → Sent**. Commit and reveal are sent together. When the last step shows **Awaiting block**, mine a block in your second terminal:

   ```bash
   ./scripts/local-stack.sh --mine 1
   ```

**✅ Done looks like:** the progress reaches a completion heading such as **Reveal confirmed** /
**Proposal enacted**, with a done banner. That's a full end‑to‑end success — your governance action
was committed and revealed on your local network.

> No device prompt appears because you signed with seed phrases, not a hardware wallet — that's
> expected. To try a hardware signer, see the
> [Hardware Wallet Compatibility Matrix](./hardware-wallet-matrix.md).

---

## 6. Shut everything down

1. Close the app window.
2. Stop the services: `./scripts/local-stack.sh --stop`
3. (Optional) full reset, wiping test data: `./scripts/local-stack.sh --clean`

---

## 7. Troubleshooting

| Symptom | Fix |
|---|---|
| `Cannot connect to the Docker daemon` | Start Docker (Docker Desktop on macOS, or `colima start` if you use [Colima](#9-optional-colima-instead-of-docker-desktop); `sudo systemctl start docker` on Linux), then re‑check with `docker ps`. |
| With Colima, the build stops with `exit code: 137`, `Killed` or `SIGKILL` | Colima's virtual machine ran out of memory (by default it has 2 CPUs and 2 GiB). Give it more, then start the network again: `colima stop`, then `colima start --cpus 4 --memory 6`. Colima remembers the size, so a plain `colima start` keeps it from then on. |
| `asm submodule not populated` / `MISSING` | Run `git submodule update --init asm`. If it's a permission error, set up GitHub SSH access. |
| **"port already in use"** on startup | Something else uses a needed port (`18443`, `60401`, `8080`, `3000`, `3001`). Find it with `lsof -i :3000` (swap the port) and stop it — or clear a previous run with `./scripts/local-stack.sh --stop`. |
| A service shows `🔄 starting` or `❌` | Wait a minute and re‑run `--status`. Still failing? View logs: `docker compose -f staging/docker-compose.local.yml logs <service>` (e.g. `asm`). |
| AppImage won't start (Linux) | Make it executable: `chmod +x Strata.Multisig_*_amd64.AppImage`, then run `./Strata.Multisig_*_amd64.AppImage`. |
| **Mnemonic** option missing on the connect screen | The app was launched from the apps menu / file manager. Close it and relaunch from a terminal with `ALLOW_DEV_MNEMONIC_SIGNING=1` (commands at the end of [section 4](#4-download-and-open-the-app)). |
| macOS: *"app can't be opened"* | Right‑click the app → **Open** the first time to get past the security prompt. |
| **Strata Administrator** never turns **Available** at login | The network needs a block: `./scripts/local-stack.sh --mine 1`, then retry the login. |
| Wallet balance stays **0** after funding | `--fund` already mines a block. Click **Refresh** in the wallet panel and wait for the balance. |
| **Confirm & Send** stays disabled | Make sure you funded the address shown on screen, then **Refresh** in the wallet panel and wait for it to finish. |
| Sending seems **stuck** on Commit or Reveal | After the pair is sent, mine a block to confirm the reveal: `./scripts/local-stack.sh --mine 1` (repeat). |
| App can't reach the network | Before sign-in, open **Node connection** with the header gear, select **Local node**, make sure **Orchestrator URL** is empty, and save. Re‑check the stack with `./scripts/local-stack.sh --status`. |
| Ledger: **"The Bitcoin app is open, but this network … needs the Bitcoin Test app"** | Local runs on a test network, so a Ledger must use the **Bitcoin Test** app (2.1.0 or later), not the Bitcoin app. Install it from Ledger Live after enabling **Settings → Experimental features → Developer mode**, open it on the device, and connect again. The Bitcoin app is for mainnet only. |
| App won't open (Linux) — missing system library error | The app needs the WebKit/GTK system libraries. Install them (see below) and try again. |

**App won't open on Linux (missing system libraries):** if the app fails to start with an error
about a missing `libwebkit2gtk` (or similar) library, install the system dependencies and retry:

```bash
sudo apt update && sudo apt install -y libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

On **macOS**, if the app won't open due to missing developer tools, run `xcode-select --install`.

**Still stuck?** Open an issue at <https://github.com/alpenlabs/alpen-multisig/issues>.

---

## 8. Quick reference

**Get the app:** <https://github.com/alpenlabs/alpen-multisig/releases/latest> (download the
asset for your system).

**Enable the Mnemonic option (development only):** launch the app from a terminal with
`ALLOW_DEV_MNEMONIC_SIGNING=1` — see [section 4](#4-download-and-open-the-app).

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
| Clean reset | `./scripts/local-stack.sh --clean` |

> **Tip:** instead of the `--fund` and `--mine` commands, you can open **`faucet-ui/index.html`**
> in your browser for clickable **Send BTC** and **Mine Blocks** buttons (it also lists the test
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

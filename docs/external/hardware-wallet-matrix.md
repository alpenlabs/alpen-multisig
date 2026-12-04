# Hardware Wallet Compatibility Matrix

**Satisfies: PRD §3.2** — Hardware wallet support requirements

## Overview

The Strata Multisig application supports hardware wallets that provide the following capabilities required by the Strata/Alpen protocol:

- **Key derivation** — BIP-84 for the Admin ID (`m/84'/{0|1}'/73'/0/0`) and BIP-86 Taproot for the Admin Wallet (`m/86'/{0|1}'/73'`)
- **Message signing** — standard Bitcoin `signMessage` (BIP-137) over a human-readable message
- **On-device display** — Signer must review action details before signing
- **HID interface** — USB communication for desktop integration

## Out of scope: `block_payout` `AdminBurn`

The Supported rows below cover the flows this application signs today: taproot key-path spends and Bitcoin
message signing. They do not cover a Payout Administrator signing the bridge `AdminBurn` leaf.

That leaf is a taproot script-path spend. Desk research on 2026-10-07 found that stock Trezor firmware, including
Safe 7 at core 2.12.5, and the Ledger Bitcoin app through 2.5.1 (with or without miniscript) cannot sign it. An
admin can still sign the same leaf with software keys. The disassembled script and the firmware citations are in
[`docs/2-discovery/22-block-payouts-spike-findings.md`](../2-discovery/22-block-payouts-spike-findings.md).

## Supported Devices

### Trezor

| Model | Status | Notes |
|-------|--------|-------|
| Trezor Model T | **Supported** | Full Taproot support, on-device display, message signing |
| Trezor Safe 3 | **Supported** | Full Taproot support, on-device display, message signing |
| Trezor Safe 5 | **Expected to work** | Same USB interface and protocol as Safe 3; not separately tested |
| Trezor Safe 7 | **Supported** | Connects over the Trezor Host Protocol (THP). The first connection in each app run shows a 6-digit code on the device; type it into the app to pair |
| Trezor One | **Not supported** | Lacks Taproot support |

**Trezor Integration:**
- Connected via USB HID
- Firmware version 2.6.0 or later recommended for full Taproot support (not checked by the app)
- On-device verification of addresses and transaction details
- Signs with Bitcoin `signMessage`

### Ledger

| Model | Status | Notes |
|-------|--------|-------|
| Ledger Nano X | **Supported** | Taproot support via Bitcoin app 2.1.0+ |
| Ledger Nano S Plus | **Supported** | Taproot support via Bitcoin app 2.1.0+ |
| Ledger Nano S | **Limited** | Memory constraints may limit complex operations |
| Ledger Blue | **Not tested** | Compatibility not verified |

**Ledger Integration:**
- Connected via USB HID
- Bitcoin app version 2.1.0 or later required — the first release with the wallet-policy format
  the application speaks (earlier 2.0.x apps use a legacy protocol; see the app's
  [changelog](https://github.com/LedgerHQ/app-bitcoin-new/blob/develop/CHANGELOG.md))
- On-device verification of addresses and transaction details
- Signs with Bitcoin `signMessage`

**Ledger app per network:** each Ledger app only accepts keys for its own coin type, so the app must
match the network.

| Network | Ledger app | Coin type |
|---|---|---|
| Mainnet | **Bitcoin** | `0'` |
| Local (regtest), testnet, signet | **Bitcoin Test** | `1'` |

The Bitcoin Test app is installed from Ledger Live after enabling **Settings → Experimental features
→ Developer mode**. On connect, the application reads which app is open and names the one to use when
the wrong app is open, no app is open, or the app is older than 2.1.0.

## Passphrases and hidden wallets

A Trezor passphrase unlocks a *hidden wallet*: a completely separate set of keys derived from
the same seed. It is the one secret in the Trezor flow that a host machine could plausibly
observe, so **Strata Multisig never asks for it on the computer.**

**Choosing which wallet to open**

One seed backs your standard wallet plus a separate wallet for every passphrase, and the
device does not remember which one you last used — the choice is made fresh on each
connection. The connect screen offers both:

| Action | Opens | Keypad |
|---|---|---|
| **Connect wallet** | your standard wallet, derived from the seed alone | no |
| **Enter passphrase on Trezor** | the hidden wallet for the passphrase you type | yes |

1. To use a hidden wallet, first enable the passphrase in your Trezor's own settings (Trezor
   Suite, or `trezorctl set passphrase enabled`). The app cannot turn it on for you, and does
   not change your device's configuration.
2. On the connect screen, choose Trezor, then press whichever of the two actions you want.
3. For a hidden wallet the device asks on its own keypad. Type the passphrase there.
4. The app keeps the device session open for the rest of your connection, so you are asked
   once — not again for the account key, the fingerprint, or each signature.

If you press **Enter passphrase on Trezor** on a device that has the passphrase switched off,
the app stops and says so. It does not quietly connect you to the standard wallet instead.

Pressing **Disconnect** ends that session. The next connection asks again, so a wallet left
open cannot be picked up by whoever uses the machine next.

**What the app never does**

- It never displays a passphrase field. There is nothing to type on the computer, so a
  keylogger on the host has nothing to capture.
- It never sends a passphrase to the device. For the standard wallet it sends an empty
  string — the absence of a passphrase — and for a hidden wallet it asks the device to prompt.
  The device answers with keys, never with the secret.

**Model support**

On-device passphrase entry needs a device keypad. Every supported model has one (Model T,
Safe 3, Safe 5, Safe 7). Trezor One does not — and is not supported by this app for other reasons (no
Taproot); if one is connected with a passphrase enabled, the app says so rather than failing
with a protocol error.

**If your Trezor is set to "always enter passphrase on device"**

That device setting makes the firmware prompt on its keypad for every connection, whichever
action you press — it does not consult the app at all. Both actions then behave the same way,
and you choose the wallet by what you type: leave it empty for your standard wallet.

**If the passphrase prompt comes back mid-session**

The device session can be dropped by the firmware — for example if another wallet application
opens enough sessions to evict it, or the device is unplugged. The device simply asks again.
Enter the same passphrase and continue: a different passphrase silently opens a *different*
wallet, whose keys are not in your multisig.

**Ledger** has no equivalent. A Ledger passphrase is attached to a separate PIN and is entered
when unlocking the device itself, before the app sees anything, so there is nothing here to
offer.

## Signing Format

Devices sign with standard Bitcoin message signing (`signMessage`, BIP-137). The message is the canonical, human-readable text the ASM defines for each action (`SigningMessage::for_action`). It names the action, its parameters, the sequence number and the network (`Network:` line), so the signer can read what they approve on the device. Signatures are 65-byte recoverable signatures, checked against the signer's P2WPKH Admin ID.

The exact message format per action, and how to check its SHA-256 yourself, are in [Verifying What You Sign](./verifying-what-you-sign.md).

## Address Derivation

Each signer uses two keys from the same seed:

| Key | Purpose | Path (Trezor, all networks; Ledger on mainnet) | Path (Ledger on Local, testnet, signet) |
|---|---|---|---|
| **Admin ID** | Signs governance actions and session challenges. It is the signer's identity in the multisig. | `m/84'/0'/73'/0/0` (BIP-84, P2WPKH) | `m/84'/1'/73'/0/0` |
| **Admin Wallet** | Pays broadcast fees (commit funding). | `m/86'/0'/73'` account (BIP-86, Taproot) | `m/86'/1'/73'` account |

Path components: `84'` / `86'` is the BIP purpose, `0'` / `1'` the coin type, and `73'` the Alpen/Strata account. Ledger uses coin type `1'` off mainnet because the Bitcoin Test app only accepts it (see [Ledger app per network](#ledger)); Trezor uses `0'` everywhere.

The Admin ID is a single address, not a range. Verify it on the device as described in [Verifying the Admin ID](#verifying-the-admin-id).

## Device Verification

Before signing any transaction, users should verify:

1. **Address verification** — The address shown in the application matches the address displayed on the hardware wallet screen
2. **Transaction details** — The action details (type, parameters, sequence number) displayed on the hardware wallet match what is shown in the application
3. **Signing prompt** — The hardware wallet clearly indicates what is being signed

### Signing in to a session

Every session begins with the device signing a short challenge, on one line:

```
Strata Session Authentication v1 | Role: <role> | Challenge: <64 hex characters>
```

| Device | Signing screen |
|---|---|
| Trezor (Safe 3, fw 2.8.7) | `Confirm message`, the text across two pages |
| Ledger (Bitcoin app 2.4.2) | `Message (n/m)` pages carrying the full line |

Both wrap the line across pages, and neither drops anything: reassembling the fragments gives back
the challenge exactly. A Trezor marks no continuation, so read across its page break with care — the
challenge is 64 characters and all of them must be there.

Earlier versions of the application laid this message out over three lines, and a Ledger answered
with a `Message hash` screen instead of the text: its Bitcoin app falls back to the hash for any
message that is not printable ASCII, and a line break is enough. The separators are now ` | `, and
the device shows the message itself. **Read the role before approving** — it is the multisig the
session will act as.

### Verifying the Admin ID

The Admin ID is a P2WPKH address derived at `m/84'/0'/73'/0/0` (`bc1…` on mainnet). A Ledger on Local,
testnet or signet derives it at `m/84'/1'/73'/0/0` instead (`tb1…`), because the Bitcoin Test app
only accepts coin type `1'` — see [Ledger app per network](#ledger). The **Verify** control beside it
opens the Admin ID Verification Certificate. Step 1 signs the line `Admin ID: <address>` — shown as
readable text on both supported devices — and Step 2 asks the device to display that same address so
it can be compared on screen.

| Device | Signing screen | Verification screen |
|---|---|---|
| Trezor (Safe 3, fw 2.8.7) | `Signing address`, then `Confirm message` | The address, headed **`Receive address`** |
| Ledger (Bitcoin app 2.4.2) | `Message (n/m)` pages with the full line | The address, headed `Address` |

> **Never send funds to the Admin ID.** A Trezor headlines the verification screen `Receive address`
> because that is its generic label for displaying an address — it is not an instruction. The Admin
> ID identifies an authority; it is not a wallet, which is why the application will not render a QR
> code for it.

If the application reports a **mismatch** instead of a confirmation, stop and escalate: the
application and the device disagree about which key is the Admin ID.

Verification is only available in a hardware session. Connected with seed words, Step 2 is shown
disabled with the reason — there is no device screen to compare against.

## Firmware Requirements

| Device | Minimum Firmware | Recommended Firmware |
|--------|------------------|---------------------|
| Trezor Model T | 2.6.0 | Latest stable |
| Trezor Safe 3 | 2.6.0 | Latest stable |
| Trezor Safe 7 | — | Latest stable |
| Ledger Nano X | 2.1.0 (Bitcoin / Bitcoin Test app) | Latest stable |
| Ledger Nano S Plus | 2.1.0 (Bitcoin / Bitcoin Test app) | Latest stable |

The app enforces the Ledger minimum: it refuses a Bitcoin or Bitcoin Test app older than 2.1.0. The Trezor minimums are recommendations; the app does not read the firmware version, and it does not block a Trezor One by model.

## Troubleshooting

### Device Not Detected

- Ensure the device is connected via USB and unlocked
- Check that your user account has permission to access USB devices (Linux: add your user to the `plugdev` group)
- Try a different USB port or cable
- Restart the application after connecting the device

### Ledger App Rejected

- **Wrong app for the network:** Local, testnet and signet need the **Bitcoin Test** app; mainnet
  needs the **Bitcoin** app. Opening the Bitcoin app on Local fails even when it is up to date —
  open Bitcoin Test instead (see the table under [Ledger](#ledger)).
- **No app open:** open the Bitcoin (or Bitcoin Test) app on the device, then connect again.
- **App too old:** update it to 2.1.0 or later via Ledger Live.

### Signing Fails

- Ensure firmware is up to date
- Verify that the device supports Taproot (BIP-86), needed for the Admin Wallet
- On a Trezor Safe 7, check the pairing code was entered for this app run
- Ensure the device is unlocked and ready to sign

### Address Mismatch

- If the address shown in the application does not match the device display, **do not sign**
- Disconnect and reconnect the device
- Verify the derivation paths match [Address Derivation](#address-derivation): the Admin ID is `m/84'/{0|1}'/73'/0/0`
- Contact support if the issue persists

## Related Documents

- [Setup Guide](./setup-guide.md) — Installation and first-run setup
- [Architecture Overview](./architecture-overview.md) — System design and signing flow

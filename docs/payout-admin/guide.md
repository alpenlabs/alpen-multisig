# Testing Payout Admin in Regtest

## Dependencies

Use macOS or Debian.

You need the **tester kit**. You can build it as described in [build.md](build.md), or you unzip a kit that you received.

You need a **Ledger** with Bitcoin Test version 2.4.6. You can install the app via Ledger Wallet.

On Debian, you need to install the following programs:

```sh
sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 ledger-wallets-udev xclip wl-clipboard lsof
```

You use one terminal for the whole test. Run every command in the kit folder.
If you built the kit from source, the location is `docs/payout-admin/target/payout-admin-test-kit/`.

## Setup

### Step 1 — Start Bitcoin Core and the App

1. Open a terminal in the kit folder.
2. Run the start script. This starts Bitcoin Core, Electrum, the kit’s ASM endpoint and the app.

   ```sh
   ./start.sh
   ```

3. The app opens. The start script has already filled in the app’s settings.

### Step 2 — Create the Admin Keys

Your Ledger is admin 1. The remaining admins 2 and 3 are hot wallets.

1. If you want to wipe the admin keys from a previous session, then run the following command. Skip this step on your first run.

   ```sh
   rm -rf /tmp/payout-signers
   ```

2. Run the following commands to create the keys of admins 2 and 3.

   ```sh
   ./admin2
   ./admin3
   ```

### Step 3 — Read the Ledger Identity

1. (Connect your Ledger via USB, unlock it and open the Bitcoin Test app.)
2. In the app, click **Ledger** and then **Connect wallet**.
3. Scroll down and select **Payout Administrator**.
4. Click **Read Ledger identity**. (On the Ledger, approve exporting the account public key if asked.)

**You should see:** the app shows the Ledger account xpub and fingerprint. Under **Settings**, it shows the error `No such file or directory`, because signers.toml does not exist yet. Setup creates it in Step 4.

### Step 4 — Set Up the Bridge

1. Run the following command to prepare the bridge for testing.

   ```sh
   ./regtest-bridge setup
   ```

2. Copy the account xpub from the app into the first prompt.
3. Copy the fingerprint from the app into the second prompt.
4. Wait until setup says it is done. (Leave the Ledger idle while you wait.)

If setup fails, run `./stop.sh` and start again from Step 1.

### Step 5 — Start the Coordinator

1. Run the following command. The coordinator keeps running in the background and writes its log to `/tmp/payout-test/server.log`.

   ```sh
   env -u DATABASE_URL ./server > /tmp/payout-test/server.log 2>&1 &
   ```

### Step 6 — Sign In

The app’s settings already point to signers.toml. Saving them makes the app load the file that setup created.

1. In the app, under **Settings**, click **Open settings**.
2. Click **Save** without changing anything. Under **Settings**, the error disappears and the app shows `regtest · 2 of 3 admins`.
3. Under **Sign in on Ledger**, click **Sign in on Ledger**.
4. (On the Ledger, review the message and select **Sign message**.)

**You should see:** the **Payout Admin** screen.

## Block Payouts Button

Each false-claim report identifies one ACK and the contest transaction ID for each claim to block. Claims may precede or follow the ACK. The app groups claims with the same operator and ACK evidence before splitting by size.

In file dialogs, use **Cmd+Shift+G** on macOS or **Ctrl+L** on Linux GTK to enter a path. On macOS, when saving, go to `/tmp/payout-test` and enter the specified filename in **Save As**.

### Step 7 — Block Immature Claim

1. In the app, click **+ Block payouts**. The **Block payouts** screen opens.
2. Run the following command. It copies a false-claim report to the clipboard.

   ```sh
   ./regtest-bridge report 1 | ./pbcopy
   ```

3. In the app, paste the clipboard into the text field and click **Verify reports**. The report is rejected ("0 valid, 1 excluded").
4. Run the following command to mine blocks.

   ```sh
   ./regtest-bridge mine
   ```

5. In the app, click **Verify reports** again. If the report is still rejected, wait a few seconds and click it again. The report is accepted ("1 valid, 0 excluded").
6. Click **Sign on Ledger**.
7. (On the Ledger, compare each screen with the app and reject the request.)
8. Click **Sign on Ledger** again. If the app shows **Try again**, click it first.
9. (On the Ledger, compare each screen with the app and accept the claim inputs.)
10. (On the Ledger, compare each screen with the app and accept the fee inputs.)
11. Under **Pending**, find the bundle with one **Verified** transaction and **1 / 2** signatures.
12. Click **Export bundle** and save it as `/tmp/payout-test/one-claim.json`.
13. Copy admin 2’s signature.

    ```sh
    ./admin2 sign < /tmp/payout-test/one-claim.json | ./pbcopy
    ```

14. Open the transaction’s **Details**.
15. Click **Paste signatures**.
16. Paste the clipboard and click **Import**.

**You should see:** the block payouts transaction shows **2 / 2** signatures and **Rebroadcast** in **Pending** until a block confirms it.

### Step 8 — Block 4 Claims, Exclude 1 Invalid Claim

1. In the app, click **+ Block payouts**.
2. Copy the false-claim reports.

   ```sh
   ./regtest-bridge report 2 | ./pbcopy
   ```

3. Paste the clipboard and click **Verify reports**. You should see "3 valid, 1 excluded" and one block payouts transaction with three claim inputs.
4. Click **Sign on Ledger**.
5. (On the Ledger, compare each screen with the app and accept the claim inputs.)
6. (On the Ledger, compare each screen with the app and accept the fee inputs.)
7. Under **Pending**, find the **Verified** transaction with three inputs and **1 / 2** signatures.
8. Click its **Export bundle** button and save it as `/tmp/payout-test/three-claims.json`.
9. Copy admin 2’s three signatures.

   ```sh
   ./admin2 sign < /tmp/payout-test/three-claims.json | ./pbcopy
   ```

10. Open the transaction’s **Details**.
11. Click **Paste signatures**.
12. Paste all three lines and click **Import**.

**You should see:** the block payouts transaction shows **2 / 2** signatures and **Rebroadcast**.

## Import Bundle Button

### Step 9 — Import a Bundle with Two Transactions

1. Create the unsigned bundle. The command prints `/tmp/payout-test/bundle.json`.

   ```sh
   ./regtest-bridge bundle
   ```

2. Click **Import bundle**.
3. Open `/tmp/payout-test/bundle.json`.

**You should see:** "Bundle imported." Under **Pending**, one bundle contains two **Unverified** block payouts transactions. Each has one claim input and **0 / 2** signatures.

### Step 10 — Verify One Transaction

1. Copy the false-claim report for one of the two transactions.

   ```sh
   ./regtest-bridge bundle-reports | ./pbcopy
   ```

2. Click **Verify false-claim reports**.
3. Paste the clipboard and click **Verify**. You should see "1 claims checked: 1 valid, 0 not included. 1 newly verified."
4. Click **Close**.

**You should see:** one transaction shows **Verified**, the other **Unverified**. Both show **0 / 2** signatures.

### Step 11 — Verify the Other Transaction and Block the Extra Claim

1. Copy the false-claim report for the other transaction plus one for a mature claim outside the bundle.

   ```sh
   ./regtest-bridge extra-reports | ./pbcopy
   ```

2. Click **Verify false-claim reports**.
3. Paste the clipboard and click **Verify**. You should see "2 claims checked: 2 valid, 0 not included. 1 newly verified." and "Imported reports found – new payouts to block."
4. Click **Block payouts**. The preview shows one block payouts transaction with only the extra claim.
5. Click **Sign on Ledger**.
6. (On the Ledger, compare each screen with the app and accept the claim and fee inputs as admin 1.)
**You should see:** under **Pending**, a new bundle with one **Verified** transaction and **1 / 2** signatures. Both transactions in the imported bundle show **Verified** and **0 / 2**.

### Step 12 — Add Admin 2’s Signatures to the Imported Bundle

1. On the bundle with two transactions, click **Export bundle** and save it as `/tmp/payout-test/imported.json`.
2. Print admin 2’s signatures, one line per transaction.

   ```sh
   ./admin2 sign < /tmp/payout-test/imported.json
   ```

3. Open the first transaction’s **Details**.
4. Click **Paste signatures**.
5. Paste the entire line beginning with that transaction’s ID and click **Import**.
6. Repeat for the other transaction using its matching line.

**You should see:** both transactions show **1 / 2** signatures.

### Step 13 — Import Admin 3’s Bad and Good Signatures

1. On the bundle with two transactions, click **Export bundle** and save it as `/tmp/payout-test/with-admin2.json`.
2. Make a copy with deliberately bad claim and fee signatures from admin 3.

   ```sh
   ./admin3 add-bad-sig < /tmp/payout-test/with-admin2.json > /tmp/payout-test/bad.json
   ```

3. Click **Import bundle** and open `/tmp/payout-test/bad.json`.

   **You should see:** "Bundle merged: 0 signatures added." Both transactions still show **1 / 2**.

4. Make a copy with good signatures from admin 3.

   ```sh
   ./admin3 add-sig < /tmp/payout-test/with-admin2.json > /tmp/payout-test/good.json
   ```

5. Click **Import bundle** and open `/tmp/payout-test/good.json`.

**You should see:** "Bundle merged: 4 signatures added." Each transaction gained a claim signature and a fee signature. Both rows show **2 / 2** and **Rebroadcast**.

## Past Transactions

### Step 14 — Confirm the Block Payouts Transactions

1. Click **Past**. The bundle command mined blocks, so the transactions from Steps 7 and 8 should show **Confirmed**.
2. Mine blocks to confirm the two transactions from the imported bundle.

   ```sh
   ./regtest-bridge mine
   ```

**You should see:** within a minute, all four block payouts transactions show **Confirmed** in **Past**. The transaction for the extra claim stays in **Pending** with **1 / 2** signatures.

## Stopping

### Step 15 — Stop Everything

1. Run the following command. It stops the app, the coordinator, Bitcoin Core, Electrum and the kit’s ASM endpoint. It deletes `/tmp/payout-test` and keeps the admin keys in `/tmp/payout-signers`.

   ```sh
   ./stop.sh
   ```

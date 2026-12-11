# Payout Admin

Both client and server have the file `signers.toml`,
which contains the xpubs of all payout admins.
Both client and server check that the xpub of the connected hardware wallet is in their respective file.
If the xpub of the hardware wallet is in the client file but not in the server file,
then the client will run but calls to the server will fail.
If the xpub is in the server file but not in the client file,
then the client won't run and therefore the server cannot be reached.
The ASM is not involved in this process because the payout admins are not part of the ASM.

## Coordinator

Each app holds its own local database of pending bundles and past transactions, in memory.
The coordinator signs admins in, synchronizes bundles between apps and persists them.
See [Payout admin local database](../specs/payout-admin-local-database.md).

- The coordinator does not broadcast. Every app broadcasts a fully signed block payouts transaction through its own Electrum server.
- The coordinator stores no false-claim reports. Co-signers get the false-claim reports outside the app.
- There is no PSBT import or export. Admins exchange whole bundles as bundle files.
  A fully signed transaction can be exported as a raw transaction.
- The coordinator checks each upload once against its own Electrum server and merges it into the stored copy.
  While that server is unreachable, it answers with a retryable error.
- Every 30 seconds the coordinator deletes the bundles that ended, by its own clock and Electrum server. A bundle has
  ended when every transaction is 6 confirmations deep or lost an input to another transaction 6 deep, or when it
  expired and no transaction of it has 1 to 5 confirmations. The 6-deep transactions move to the coordinator's
  Past list (Postgres table `payout_admin_past`), which is kept forever and never checked again.
- The coordinator accepts an upload even if its transactions are already in Past. Each Past entry stays there,
  counts as final for the uploaded bundle, and is shown once in Past. Normal cleanup deletes the ended bundle.
- Each app applies the same rule to its own copy, with its own clock and Electrum server. After a sign-in, an app keeps
  a bundle that the coordinator has not acknowledged yet, even if it ended. Only an answer that refuses the bundle as
  invalid (HTTP 400, 409, 413, 415, 422) ends that; timeouts and other failures are retried.
- Each sync skips listed files identical to the app's held copies and verifies all other listed files before merging.
  Refusal messages reflect the current sync. The app checks unknown coordinator Past entries each sync until its own
  Electrum server confirms them.
- Without the coordinator, the app runs in offline mode. Admins exchange bundle files and must export all pending
  bundles before closing the app, because closing it deletes the local database.

## Fees

The fee of a block payouts transaction is fixed when the transaction is created.
The fee cannot be bumped afterwards. This is accepted.
A higher fee changes the transaction ID, so all payout admins would have to sign again.
If a block payouts transaction does not confirm, the payout admins create a new one for the same claims at a higher fee rate.
The old transaction is removed once the new one confirms.

## Signer Rotation

When payout admins need to be rotated, both the clients and the server need to change their `signers.toml`. The client restarts automatically; the server needs to be restarted. This creates a view of the app for the new set of admins. Pending transactions for the old admins become hidden and can therefore no longer be signed. Past transactions remain visible. However, the old state is not deleted. Switching `signers.toml` back makes the pending transactions for old admins visible again, while pending transactions for the new admins become hidden. That being said, pending transactions expire after 4 days even when they are hidden. It is recommended that admins ensure their list of pending tranactions is empty before they rotate.

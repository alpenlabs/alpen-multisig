# Payout Admin

Both client and server have the file `signers.toml`,
which contains the xpubs of all payout admins.
Both client and server check that the xpub of the connected hardware wallet is in their respective file.
If the xpub of the hardware wallet is in the client file but not in the server file,
then the client will run but calls to the server will fail.
If the xpub is in the server file but not in the client file,
then the client won't run and therefore the server cannot be reached.
The ASM is not involved in this process because the payout admins are not part of the ASM.

## Fees

The fee of a block payouts transaction is fixed when the transaction is created.
The fee cannot be bumped afterwards. This is accepted.
A higher fee changes the transaction ID, so all payout admins would have to sign again.
If a block payouts transaction does not confirm, the payout admins create a new one for the same claims at a higher fee rate.
The old transaction is removed once the new one confirms.

## Signer Rotation

When payout admins need to be rotated, both the clients and the server need to change their `signers.toml`. The client restarts automatically; the server needs to be restarted. This creates a view of the app for the new set of admins. Pending transactions for the old admins become hidden and can therefore no longer be signed. Past transactions remain visible. However, the old state is not deleted. Switching `signers.toml` back makes the pending transactions for old admins visible again, while pending transactions for the new admins become hidden. That being said, pending transactions expire after 4 days even when they are hidden. It is recommended that admins ensure their list of pending tranactions is empty before they rotate.

# **PRD: Admin multisig app**

**Background**

The Strata protocol specifies several multisigs for administrative functions, 
namely the Strata Administrator, the Strata Sequencer Manager, the Strata Security Council, 
and the Payout Administrator. Additionally, the Alpen protocol specifies an administrative 
multisig, the Alpen Administrator. This document specifies requirements for a comprehensive 
cross-platform desktop application ("the application") that enables easy and secure 
management of these multisigs by their respective signers.

**Roles**

Bridge Operators: a user whose public key was included in the canonical list of 
bridge operators at the time of a Strata bridge deposit.

Alpen Administrator Signer: a user whose public key is listed in the Alpen consensus 
protocol as one of the signer keys on the Alpen Administrator multisig.

Strata Administrator Signer: a user whose public key is listed in the Strata consensus 
protocol as one of the signer keys on the Strata Administrator multisig.

Strata Sequencer Manager Signer: a user whose public key is listed in the Strata consensus 
protocol as one of the signer keys on the Strata Sequencer Manager multisig.

Strata Security Council Signer: a user whose public key is listed in the Strata consensus 
protocol as one of the signer keys on the Strata Security Council multisig.

Payout Administrator Signer: a user whose public key is included as a spender of the 
`Admin Block Payouts` transaction in the Strata bridge bitcoin script securing
one or more bridge UTXOs.

Note: Where the term "user" is used as part of a requirement without further specification, 
the requirement applies to all roles described above.

**Requirements**

1.
   1. The user MUST be able to run the application locally on their desktop on an up-to-date 
      version of the latest Long Term Support (LTS) release of the Debian Linux, Mac, or Windows 
      operating system, using computer hardware with a minimum of 8 GB RAM, 2c4t CPU, 1 TB SSD, 
      and 20 Mbps internet.
      1. The desktop application should run on both x86 and ARM architectures, whether built 
         from source or run as a binary.
   1. Builds of the application MUST be [reproducible](https://reproducible-builds.org/docs/definition/).
   1. The user SHOULD be able to cryptographically verify that the application binary they are 
      running was published and approved by multiple employees of Alpen Labs.
      1. For example, by cryptographically signing the SHA256 hash of the binary and distributing 
         the public signing key through multiple trusted channels.
    1. The user MUST be able to install or run the application with either a single terminal command 
       or double-click on an application icon.
        1. The installation of dependencies MUST take no more than one additional command or click, 
           if any additional steps are required at all for installing dependencies.
        1. Any clicks required to approve administrative privileges for installing the application 
           can be disregarded for this requirement.
1.
   1. The application MUST support accessing read/write functionality for bitcoin and Strata 
      using either a trusted RPC endpoint or by connecting to a Strata node running locally on the 
      same desktop.
        1. The user MUST be able to select a trusted RPC endpoint run on the [https://stratabtc.org](https://stratabtc.org) 
           domain for accessing read/write functionality for bitcoin and Strata, or enter their 
           own custom RPC URL.
        1. The default connection method MUST be connecting to a node running locally on the 
           same desktop.
            1. If no local node is detected, then the user MUST be prompted to either turn on 
               their local node or switch the connection method to use a trusted RPC endpoint.
        1. If the user is running a local Strata node, the application SHOULD be able to access 
           read/write functionality for bitcoin and Strata using that node with no additional 
           effort from the user.
1.
   1. The user MUST be able to select the multisig they want to interact with. The supported 
      multisigs MUST be:
      - Alpen Administrator multisig. MUST be usable exclusively by all Alpen Administrator signers.
      - Strata Administrator multisig. MUST be usable exclusively by all Strata Administrator signers
      - Strata Sequencer Manager multisig. MUST be usable exclusively by all Strata Sequencer Manager signers.
      - Strata Security Council multisig. MUST be usable exclusively by all Strata Security Council signers.
      - Payout Administrator multisig. MUST be usable exclusively by all Payout Administrator signers.
   1. The user MUST be able to connect a supported hardware signer to sign messages and transactions with.
      1. For all multisigs other than the Payout Administrator, supported hardware signer models 
         MUST include the following:
         - Ledger Nano S+
         - Ledger Nano X
         - Ledger Nano Gen 5
         - Ledger Flex
         - Ledger Stax
         - Trezor One
         - Trezor Model T
         - Trezor Safe 3
         - Trezor Safe 5
         - Trezor Safe 7
      1. For the Payout Administrator, supported hardware signer models MUST include the following:
         - Ledger Nano S+
         - Ledger Nano X
         - Ledger Nano Gen 5
         - Ledger Flex
         - Ledger Stax
      1. If the user is connecting a Ledger hardware signer, and the user does not have the correct
         app open based on their current network setting, then when the user tries to connect the 
         hardware signer, the user MUST receive an error message that tells them that they have the
         wrong app open, and tells them which Ledger app they should have open instead.

   1. Admin ID:
      1. If the user selected the Payout Administrator in the previous step, then the application 
         MUST use the user’s connected hardware signer to generate an “Admin ID” represented by 
         a P2TR bitcoin address generated using the [BIP-86-compliant](https://bips.dev/86/) 
         `m/86'/0'/73'/0/0` derivation path, where `73'` is the hardened account used to generate 
         the Admin ID, and `/0/0` are the change and address indexes, respectively. The Admin ID 
         MUST be used for authenticating with the multisig app orchestrator server and the associated
         extended public key should be usable in the `Admin Block Payouts` transaction script, 
         as described in Requirement 6.
      1. If the user selected any multisig other than the Payout Administrator in the previous step, 
         then the application MUST use the user’s connected hardware signer to generate an “Admin ID” 
         represented by a P2WPKH bitcoin address generated using the [BIP-84-compliant](https://bips.dev/84/) 
         `m/84'/0'/73'/0/0` derivation path of the connected hardware signer, where `73'` is the 
         hardened account used to generate the Admin ID, and `0` is the address index. The Admin ID 
         MUST be used for authenticating with the multisig app orchestrator server and signing all admin 
         subprotocol update-related messages. For the avoidance of doubt, the Admin ID MUST NOT 
         be used to sign any bitcoin transactions.
   1. Admin Wallet: The application MUST use the user’s connected hardware signer to generate an 
      “Admin Wallet” using the [BIP-86-compliant](https://bips.dev/86/) `m/86'/0'/73'/n/n` derivation 
      path, where `73'` is the hardened account used to generate the Admin Wallet, and `/n/n` are 
      the change and address indexes, respectively.
   1. The user MUST be able to clearly read and understand each message they are signing on 
      their hardware signer screen, to be able to visually verify that the message they are
      signing matches what they are expecting based on what they are seeing in the application UI.
   1. After connecting their hardware signer, but before signing in, the user MUST be 
      able to click a “Verify” button next to the Admin ID that enables them to:
      
      - View their Admin ID
      - Generate an “Admin ID Verification Certificate” by signing their Admin ID with 
        the Admin ID’s private key
      - Copy the generated Admin ID Verification Certificate to their clipboard, and
      - Click a button to view / verify the Admin ID on their hardware signer screen
      
      so that they can propose to have the Admin ID added to the canonical list of multisig signers.
      
      See wireframes for this feature [here](https://drive.google.com/drive/folders/1O9wgZ-UwvJ03VRuaaDadKnSpcW0ySnr1?usp=drive_link).
      
      1. Anyone with the Admin ID Verification Certificate MUST be able to independently use 
         the Admin ID Verification Certificate to derive the Admin ID’s compressed public key.
   1. After connecting their Admin ID and Admin Wallet, the user MUST sign a nonce with the 
      private key of their Admin ID to gain access to the UI for the selected multisig.
      1. The user MUST only be given access to the "Pending" proposals UI for the selected multisig 
         if the address that they have signed the nonce for is on the canonical list of multisig signers.
         1. In the case of the Payout Administrator, a signed-in Payout Administrator signer MUST only see
            "Pending" proposals for which their extended public key is included in the `Admin Block Payouts`
            spending script.
      1. If the user produces an invalid sign-in signature, then the user SHOULD be shown a critical 
         error message saying so.
      1. If the user produces a valid sign-in signature, but the connected Admin ID is not on the 
         canonical list of signers on the selected multisig, then the user SHOULD be shown a critical 
         error message saying so.
   1. After gaining access to view the selected multisig's "Pending" transactions, the user MUST be able 
      to close the selected multisig UI and go back to the multisig selection screen.
   1. After gaining access to view the selected multisig's "Pending" transactions, the user MUST be able 
      to disconnect the selected address and go back to the wallet connection screen.
      
1.
   1. After signing-in to the application, the user MUST be able to view their Admin ID, generate an 
      Admin ID Verification Certificate, and view their Admin ID on their hardware signer screen, as 
      described in Requirement (3.iii.a) above and shown in wireframes 
      [here](https://drive.google.com/drive/folders/1O9wgZ-UwvJ03VRuaaDadKnSpcW0ySnr1?usp=drive_link).
   1. The user MUST be able to manage their Admin Wallet using the application, including:
      1. Balance: The user MUST be able to see the total BTC balance of the wallet 
         (net of unconfirmed send and receive transactions) and the net balance of 
         all unconfirmed send and receive transactions.
      1. Addresses: The user MUST be able to see each address in the wallet that holds 
         a balance along with the current balance of each address (net of unconfirmed 
         transactions).
      1. Transactions: The user MUST be able to see each unconfirmed transaction sent 
         from the Admin Wallet and have the ability to bump the fee rate.
      1. Receive: see the first unused address in the wallet’s `address` index, in both 
         text and QR code formats.
         1. Clicking on the address text or QR code MUST copy the address to the user’s 
            clipboard.
         1. The user MUST be able to click a button to view their receive address on their 
            hardware signer screen to verify that the address they see in the UI was actually 
            derived from the seed phrase loaded in their connected hardware signer.
         1. Each address SHOULD be “one-time use” i.e. after the user has received BTC in a 
            given address, the app MUST automatically rotate the address on the “receive” 
            screen to show a different, unused address.
      1. Send BTC:
         1. Send to: The user MUST be able to enter any standard bitcoin address to send to 
            i.e. P2PK, P2PKH, P2SH, P2WPKH, P2WSH, P2TR. If the user enters an output type 
            that is not standard or consensus valid, then the user MUST be shown a critical 
            error message: "Destination must be a bitcoin address." If the user enters a 
            destination address that is not a bitcoin address on the correct network 
            (e.g. the user enters a testnet bitcoin address when the wallet is currently 
            connected to bitcoin mainnet) then the user MUST be shown a critical error message: 
            "Destination must be a [correct network] bitcoin address." where [correct network] 
            says `mainnet` or `testnet`, depending on which network the wallet is connected to.
         1. Amount: The user MUST be able to specify any valid amount of BTC to send. 
            A “valid amount” is any amount where `amount` ≤ `wallet balance - (fee rate s/vB * transaction size vB)` , 
            or click a “Max” button to automatically enter the maximum allowed amount. 
            If the user enters a send amount that results in `send amount + mining fee > wallet balance` , 
            then the user MUST be shown a critical error message: “Insufficient funds”.
            For the avoidance of doubt, the user MUST be able to spend unconfirmed UTXOs.
         1. The user MUST be able to manually specify the fee rate of their send transaction 
            in s/vB, in increments of 0.1 s/vB up to 10,000 s/vB. The default fee rate shown 
            MUST be the “next block” fee rate provided by the Bitcoin Core node that the 
            application is connected to.
         1. Change from the send transaction (if any) MUST be sent to the first unused address 
            in the wallet’s `change` index.
         1. There MUST be a "Confirm" button that is disabled by default, and is only enabled 
            when all send form text entry fields are correctly filled.
            1. Clicking the "Confirm" button when it is enabled MUST send a bitcoin transaction 
               to the user’s connected hardware signer; if the user confirms the transaction on 
               their hardware signer, then the transaction MUST be sent to the bitcoin network 
               for confirmation and the user MUST be shown the transaction ID; if the user rejects 
               the transaction in their hardware signer then nothing should happen in the UI and 
               the user can either click “Confirm” to try again or else back out of the “send” screen.
               
1.
   1. The requirements in this section MUST only apply to the following multisigs, unless explicitly 
      stated otherwise:
      - Alpen Administrator multisig
      - Strata Administrator multisig
      - Strata Sequencer Manager multisig
      - Strata Security Council multisig
   1. Proposals should be categorized into either "In progress" or "Past" proposals, with one
      of the following statuses:

      In progress:
         - Pending: A proposal that is "Pending" has not expired but has also not reached the required 
           quorum of approval signatures.
         - Approved: A proposal that is "Approved" has reached the required quorum of approval
           signatures, and has not expired, but has also not yet been confirmed onchain.
         - Awaiting enactment: An "Awaiting enactment" update is an update that has reached the required 
           quorum of approval signatures and has been confirmed onchain, but has not yet been enacted.

      Past:
         - Enacted: A proposal that is "Enacted" has been approved, confirmed onchain, and enacted.
         - Expired: A proposal that is "Expired" is a proposal that has not reached the "Awaiting enactment" 
           status within `7` days after the proposal is first created.
         - Canceled: A proposal that is "Canceled" has had a corresponding cancellation proposal
           approved and confirmed onchain.

      1. All "Pending", "Approved", and "Expired" proposals MUST be kept offchain and accessible/visible 
         only to multisig signers, unless a signer has explicitly chosen to broadcast the proposal to bitcoin.
   1. The user MUST be able to see all "Awaiting enactment" proposals.
      1. For each "Awaiting enactment" proposal, the user MUST be able to see how much time in blocks 
         and wall time is left until the proposal is enacted.
      1. The user MUST be able to cancel any "Awaiting enactment" proposal.
         1. The user MUST be able to create a cancellation proposal for a given "Awaiting enactment" 
            update.
      1. For the avoidance of doubt, this subsection (iii) does not apply to the following multisigs / 
         transaction type, because they do not produce proposals that have an "Awaiting enactment" or 
         "Canceled" status:
         - Strata Sequencer Manager multisig
         - Strata Security Council multisig (Defcon 1 transaction)
   1. The user MUST be able to see all "Pending" proposals, including how much time is left before the 
      "Pending" proposal expires and how many approval signatures the "Pending" proposal has received 
      (if any) out of the total number of required signatures.
      1. The user MUST be able produce an approval signature for any "Pending" proposal they have not 
         already produced an approval signature for.
         1. The user MUST be able to copy all available approval signatures for a given "Pending" 
            proposal to their clipboard.
         1. The user MUST be able to create an approval transaction for a given "Pending" proposal, 
            paste in the quorum of signatures required to approve the proposal, and broadcast the 
            approval transaction to bitcoin for confirmation either using the application's bitcoin 
            RPC or by copying the raw transaction to the clipboard and broadcasting the transaction 
            through any other bitcoin RPC. This flow SHOULD have a UI/UX similar to the “send” 
            screen in the “wallet” section.
         1. The user whose signature causes the proposal to reach its quorum SHOULD be 
            given the option of creating, signing, and broadcasting the bitcoin transaction 
            necessary for the proposal to be confirmed on bitcoin, or declining to do so.
   1. The user MUST be able to see all "Approved" proposals, including how much time is left before the 
      "Approved" proposal expires.
      1. "Approved" proposals MUST have a "Send" button that, when clicked, enable the user to create, 
         sign, and broadcast the bitcoin transactions necessary for the update to be confirmed on bitcoin,
         with a UI/UX similar to the “send” screen in the “wallet” section.

   1. The user MUST be able to see all "Past" updates.
   1. The user MUST be able to propose new updates on all of the multisigs they are a signer on.
      - Alpen Administrator multisig:
        - Alpen verification key update.
        - Alpen Administrator Signer update.
      - Strata Administrator multisig:
        - Safe Harbor address update.
        - Strata verification key update.
        - Strata Administrator Signer update.
        - Security Council Signer update.
        - Bridge Operator update.
      - Strata Sequencer Manager multisig:
        - Strata Sequencer Manager Signer update.
        - Sequencer key update.
      - Security Council multisig:
        - Defcon 1 transaction
        - Defcon 3 transaction
        
1.
   1. The requirements in this section MUST only apply to the Payout Administrator multisig, unless 
      explicitly stated otherwise.
   1. The user MUST be able to see all "Pending" `Admin Block Payouts` transactions, along with the 
      following metadata about the transactions:

      - How much time is left before the "Pending" `Admin Block Payouts` transaction expires
      - The transaction ID of the "Pending" `Admin Block Payouts` transaction
      - How many `Admin Block Payouts` inputs are part of the transaction, the specific inputs 
        included, and how many of the inputs have been verified by one or more imported false claim 
        reports.
      - How many approval signatures the "Pending" `Admin Block Payouts` transaction has received 
        out of the total number of required signatures.

   1. After signing-in to the Payout Administrator UI with a live orchestrator, the user MUST see 
      all "Pending" and "Past" transactions that have synced with the orchestrator server and/or 
      been confirmed onchain:

      Pending:
         - Proposed, but not reached quorum and not expired
         - Proposed, reached quorum, not expired, but not yet sent
         - Proposed, reached quorum, and sent, but not yet confirmed

      Past:
         - Proposed, reached quorum, sent, and confirmed

   1. If there are any "Pending" `Admin Block Payouts` transactions waiting to be signed, the user 
      MUST see them in the "Pending" tab waiting for their signature.
   1. If there are any "Pending" `Admin Block Payouts` transactions waiting to be sent, the user
      MUST see them in the "Pending" tab, and the application should automatically broadcast
      the transaction to the bitcoin network.
      1. For each unconfirmed “Pending” `Admin Block Payouts` transaction, there MUST be a 
         “Rebroadcast” button and a “Copy to clipboard” button.
         1. Clicking the “Rebroadcast” button MUST attempt to rebroadcast the transaction through 
            the bitcoin node that the application is connected to.
         1. Clicking “Copy to clipboard” MUST copy the raw transaction details to the user’s 
            clipboard, which the user can then paste into a different interface for broadcasting 
            bitcoin transactions.
   1. The user MUST NOT be able to sign a Pending transaction until all inputs are verified by one 
      or more false claim reports imported by the user. Verified = the claim associated with the input 
      was made by an operator who made a false claim that was confirmed on bitcoin.
   1. The user MUST be able to import one or more false claim reports that are used to verify inputs 
      on any/all "Pending" transactions.
      1. If no inputs on a transaction are verified, then the transaction MUST be marked as “Unverified”.
      1. If only some of the inputs on a given transaction are verified, then the user MUST have to
         continue to import reports until all inputs are verified.
         1. The user MUST be able to see the total number of inputs on a transaction, and how many are 
            verified e.g. “21/25 verified”.
         1. The user MUST be able to see which inputs are verified, and which are not.
      1. If any inputs derived from the imported report(s) are not included on any of the Pending 
         transactions, then the app should show the user a popup message that says:
         
         ```
         Imported reports found – new payouts to block.
         [block payouts button]
         ```

      1. Clicking the “Block payouts” button on the popup should automatically create a new bundle 
         containing one or more transactions with the new inputs derived from the report(s) in the 
         previous step, and take the user to the signing page to sign the new transactions in the 
         new bundle and select the fee rate they want to pay for each transaction in the bundle.
   1. After the user has successfully verified all inputs in an `Admin Block Payouts` transaction 
      and added their signature(s), the user should be able to download a new `Admin Block Payouts` 
      bundle file with their signature(s) added to the rest of the information that was in the 
      bundle file.
   1. If the user’s signature results in a quorum of signatures on the transaction, then the user 
      should be able to:
      
      - Download fully signed transaction file
      - Download a new `Admin Block Payouts` bundle file with their signature(s) added to the rest 
        of the information that was in the bundle file
        
   1. If the user’s signature results in a quorum of signatures on the transaction, then the
      transaction should be automatically broadcast to the bitcoin network.
   1. Each transaction that is part of a bundle should confirm and get moved into the “Past” tab 
      independently of the rest of the transactions in the bundle.
   1. An `Admin Block Payouts` transaction MUST expire if it has not been confirmed 
      within `4` days after first being proposed, or if any of the inputs are spent in a different 
      transaction that is confirmed on bitcoin — whichever comes first.
      1. "Expired" `Admin Block Payouts` transactions MUST be hidden in the app UI, but otherwise
         remain part of their given bundle.
   1. The user MUST be able to see all "Past" `Admin Block Payouts` transactions, including their 
      block timestamp, and transaction ID.
   1. After signing in to the Payout Administrator UI with a live orchestrator, the user MUST be able 
      to click a “Block payouts” button to create an `Admin Block Payouts` proposal bundle. An 
      `Admin Block Payouts` proposal bundle consists of one or more “false claim reports” imported by the 
      user, and one or more bitcoin transactions. The application uses the imported false claim reports 
      to derive the `Admin Block Payouts` outpoints that are then added as inputs to the `Admin Block Payouts` 
      transactions.
      1. The application MUST verify that the false claim proofs contained within the false claim reports 
         are valid, and ignore any claims whose false claim proofs are invalid.
      1. The application MUST ignore any `Admin Block Payouts` outpoints that have already been spent in a 
         confirmed transaction.
      1. If there are too many inputs for a single transaction, then the app MUST automatically split 
         the inputs into multiple transactions, each transaction as large as it can possibly be under 
         current Bitcoin Core standardness and consensus rules, until all inputs are added. These transactions 
         should be visually distinguished in the UI as being associated with the same proposal bundle.
      1. After the user has successfully verified the false claim report(s) and added their signature(s), 
         the user MUST be able to download an `Admin Block Payouts` bundle file containing all of the signed 
         transactions in this bundle.
      1. The user MUST be able to specify a fee rate in s/VB and in increments of 0.1 s/VB up to 
         10,000 s/vB.
         1. The input(s) used to pay the mining fee for the transaction MUST come from the user’s 
            connected Admin Wallet, and any change MUST also be sent to the first unused change 
            address in the Admin Wallet.
         1. The user MUST see a preview of the transaction fee given the specified fee rate.
         1. The user MUST receive a critical error message if their Admin Wallet does not have 
            sufficient funds to pay the given transaction fee.
            1. “Admin Wallet has insufficient funds to pay this transaction fee.”
      1. For each transaction being created, the user MUST see each of the `Admin Block Payouts` 
         inputs that are included in the transaction, and a numeric total for the number of 
         `Admin Block Payouts` inputs.
      1. If there are no critical error messages, the user MUST be able to click a “Confirm” button 
         that will create the transaction and add their signature(s) to the transaction.
         1. After the user has created and signed the transaction, it should be added to the 
            "Pending" tab.
         1. Other signers should see the transaction proposal(s) in their "Pending" tab marked 
            "Unverified" until they import their own copy of the false claim report(s), which 
            are verified against the proposal bundle.

————————————————————————————————————————————————  
————————————————————————————————————————————————  
————————————————————————————————————————————————

# ADDITIONAL TECHNICAL REFERENCES -- SUPPLEMENTARY TO PRD

# **\[External copy\] Admin Multisig Orchestrator Server \- Design Guidelines & Architectural Notes**

This document provides context and development guidelines for the backend "orchestrator server" supporting the client-side half of the Admin Multisig App. The client-side user experience is defined in Admin Multisig App PRD (see above)).

## **1\. Scope**

1. The server MUST NOT redefine, reinterpret, or override any governance or validity rule defined in SPS-65: Strata Administration Subprotocol.\*\*

1. The server MUST function exclusively as an offchain coordination service for:

   * Proposal creation.  
   * Signature collection.  
   * Proposal state tracking prior to quorum.  

1. All canonical validity rules, including but not limited to:

   * Signature threshold checks,  
   * Sequence number validation,  
   * Replay protection,  
   * Update lifecycle enforcement,  
   * Cancellation semantics,  
   * Confirmation depth requirements,  

MUST be enforced exclusively by the onchain subprotocol implementation.

1. The server MAY perform basic hygiene checks (e.g., malformed signatures, duplicate signatures, structural validation), but such checks MUST NOT be treated as authoritative protocol validation.

## **2\. Operational Assumptions**

1. The server is expected to be operated by Alpen Labs and maintained with high availability.  
1. The server MUST NOT be a single point of failure for the ability of signers to execute valid administrative updates.  
1. In the event that the server becomes unavailable, signers MUST still be able to:  
   1. See admin update transactions that have been confirmed on bitcoin, and their current status,
   1. Construct valid approval or cancellation transactions,  
   1. Aggregate signatures manually,  
   1. Broadcast transactions directly to Bitcoin.

## **3\. Authority Isolation and Access Control**

1. The server MUST enforce strict separation between multisig authorities.  
1. For a selected multisig authority:  
   1. Only addresses present in the canonical signer set for that authority (as derived from the ASM State) MUST be granted access to:  
      1. View pending proposals,  
      2. Create proposals,  
      3. Submit approval signatures,  
      4. Submit cancellation signatures.  
   1. Any entity whose address is not in the canonical signer set for that authority MUST be treated as a non-signer.  
1. A non-signer MUST NOT be able to view any pending proposals or infer the existence of pending proposals.  
1. A signer of one multisig authority MUST be treated as a non-signer with respect to all other multisig authorities.  
1. Access control decisions MUST be evaluated against the canonical signer set derived from current onchain state.  
1. If the signer set changes onchain:  
   1. The server MUST update its access control rules accordingly.  
   1. Any session authorization MUST reflect the canonical signer set at the time of authorization.

### **Authentication and Session Model**

1. Every server request that accesses or modifies multisig state MUST be authenticated.  
1. Authentication MUST provide:  
   1. Proof-of-possession of a canonical signer private key.  
   1. Explicit scoping to a single multisig authority.  
   1. Bounded validity (e.g., expiration or revocation capability).

### **Implementation Notes**

One acceptable authentication mechanism is the use of ephemeral session keys. Under this model:

1. The client generates an ephemeral keypair at session initiation.  
1. The signer signs a structured authentication message using their canonical administrative key. The message MUST:  
   1. Attest to the ephemeral public key.  
   1. Bind the session to a specific multisig authority.  
   1. Include a nonce and/or expiry.  
1. The server MUST:  
   1. Verify the signature against the canonical signer set derived from the ASM STF.  
   1. Bind the ephemeral public key to the selected authority.  
   1. Treat the ephemeral key as the authenticated session identity.  
1. **All subsequent requests MUST be signed using the ephemeral private key.**

The system includes distinct authority roles (e.g., Strata Administrator, Strata Sequencer Manager, Alpen Administrator). Each role has its own signer set and governance scope as defined onchain.

The server must enforce strict separation between these roles:

* Signers must only be able to view proposals associated with the multisig(s) for which their address is a canonical signer.  
* Signers must not be able to view proposals belonging to other roles.

The server must run the ASM STF to get the canonical set of signers for each authority, so that in case of changes to the signing set, the access control is maintained. This is necessary since the execution are delayed.

## **4\. Proposal Semantics**

1. Proposals are identified by:

```rust
ActionId = hash(MultisigAction, SeqNo)
```

1.   
   `SeqNo` MUST be a 64-bit unsigned integer (`u64`).

1. The server MUST treat `ActionId` as stable and idempotent.

1. If a proposal with the same `(MultisigAction, SeqNo)` already exists:

   1. The server MUST reject duplicate creation.  
   1. The server MUST NOT mutate the existing proposal.  

1. The server MUST support multiple distinct proposals for the same `SeqNo`.

## **4\. Safe Multisig and Deviation**

The administrative multisig model differs from the Safe multisig model on Ethereum.

1. In the Safe Model:  
   1. Proposal `N+1` cannot execute until proposal `N` is executed or explicitly cancelled.  
1. In the Strata/Alpen administrative model:  
   1. A proposal that does not reach quorum MAY be skipped.  
   1. A proposal with a higher `SeqNo` MAY be executed without requiring explicit onchain rejection of earlier unresolved proposals.  
1. The server MUST NOT enforce strict ordering between sequence numbers.  
1. If signers wish to preserve strict ordering:  
   1. That coordination MUST occur voluntarily.  
   1. The server MAY expose metadata to support coordination.  
   1. The server MUST NOT enforce ordering constraints.

## Code Sketch

This section sketches the what the server might look like for a single `Role`.

## **Storage**

At minimum, the server needs three maps.

```rust
// SeqNo -> Vec<ActionId>
actions_by_seqno: Map<SeqNo, Vec<ActionId>>

// ActionId -> MultisigAction
action_by_id: Map<ActionId, MultisigAction>

// ActionId -> Vec<Signature>
sigs_by_id: Map<ActionId, Vec<Signature>>
```

```rust
/// Minimal backend API for offchain proposal coordination and signature aggregation.
pub trait MultisigBackend {
    type SeqNo;
    type ActionId;
    type Action;
    type Signature;

    /// Return the last confirmed sequence number for this authority.
    /// The canonical source is onchain; the backend may cache.
    fn get_last_seqno(&self) -> Self::SeqNo;

    /// Create a new action and store the creator's signature.
    /// Returns false if the computed ActionId already exists.
    fn create_update_action(
        &mut self,
        action: Self::Action,
        seq: Self::SeqNo,
        sig: Self::Signature,
    ) -> bool;

    /// Append an approval signature for an existing action.
    fn approve_action(&mut self, id: Self::ActionId, sig: Self::Signature);

    /// Fetch the action payload.
    fn get_update_action(&self, id: Self::ActionId) -> Option<Self::Action>;

    /// Fetch signatures collected so far.
    fn get_signatures(&self, id: Self::ActionId) -> Vec<Self::Signature>;

    /// List action ids associated with a particular seqno.
    fn get_action_ids_by_seqno(&self, seq: Self::SeqNo) -> Vec<Self::ActionId>;
}
```

```rust
ActionId = hash(MultisigAction, SeqNo)
type SeqNo = u64;

fn create_update_action(action: MultisigAction, seq: SeqNo, sig: Signature) -> bool {
    let id = compute_action_id(seq, &action);

    // Basic hygiene checks are appropriate server-side (e.g., signature shape,
    // duplicate signer indices). Canonical validity is still enforced onchain.
    validate_sig(id, &sig);

    // Reject duplicates to keep proposal ids stable and idempotent.
    if action_by_id.contains_key(&id) {
        return false;
    }

    actions_by_seqno.entry(seq).or_default().push(id);
    action_by_id.insert(id, action);
    sigs_by_id.entry(id).or_default().push(sig);

    true
}
```

————————————————————————————————————————————————  
————————————————————————————————————————————————  
————————————————————————————————————————————————

# **\[External copy\] SPS-50 L1 transaction header and interpretation**

| ID | SPS-50 |
| ----- | ----- |
| Name | L1 transaction header and interpretation |
| Authors | Trey Del Bonis trey@alpenlabs.io |
| Status | Review |
| Dependencies | none |

Signoffs:

* \[x\] CTO: @Pramod Kandel  
* \[x\] EM: @Barak

## Introduction

All protocol transactions that need to be directly recognized by state machines MUST be tagged with a header. This aids in simplifying transaction recognition so that we can have a shared initial pass to collect transactions without having to parse them further before passing them off to subprotocol handling logic to update ASM state.

## Implementation

### Identification

This header is a conventional OP\_RETURN output which MUST be in position 0\.

```
OP_RETURN
<data>
```

The tagged data contains the header data itself.

### Format

| Width | Purpose | Example (not specification) |
| ----- | ----- | ----- |
| 4 | `magic`, to identify protocol instance | ASCII `TREY` |
| 1 | `subprotocol` ID | 1 |
| 1 | `tx_type`, as defined by subprotocol | 7 |
| rest ≤ 74 | `aux`iliary | type-specific |

It is important that the `magic` bytes field be a well-defined constant length, even between unrelated deployments, in order to ensure that the `aux` field is always at least a certain length and guarantee that particular tx formats always have a consistent length to rely on. If a tx format had, for example, a 64 byte signature in the aux field, but a deployment set the magic to be some 16 byte magic value for fun, then the header would be 82 bytes and overflow the standardness limit.

### Interpretation

One point to note is that the version and tx type fields have slightly nonorthogonal purposes. We plan on using multiple version fields in parallel, but for different purposes. We expect granularity of upgrades to be at the level of enabling or disabling the recognition of entire (sub)protocol versions at a time.

## Versions List

This list isn’t intended to be the source of truth, but will be updated when we define versions in other subsequent spec docs, or tentatively planning for them in advance.

| Version | Name |
| ----- | ----- |
| 0 | Upgrade |
| 1 | Orchestration layer checkpointing |
| 2 | Bridge v1 |
| 3 | Execution DA |
| 254 | Debug |

## Attribution

This specific layout design was introduced by Pramod Kandel.

Copyright waived CC 0\.

————————————————————————————————————————————————  
————————————————————————————————————————————————  
————————————————————————————————————————————————

# **\[External copy\] SPS-51 Generic simple envelope format**

| ID | SPS-51 (formerly SPS-envelope) |
| ----- | ----- |
| Name | Generic envelope format |
| Authors | Trey Del Bonis trey@alpenlabs.io |
| Status | Review |
| Dependencies | [SPS-50](https://www.notion.so/1c5901ba000f80608cf8fdd9781666db?pvs=21) |

## Introduction

The purpose of this document is to describe a generic envelope format that we use for writing moderately-large payloads to L1. This is similar to the ordinals inscription format, but removing tagging and metadata functionality that is irrelevant.

## Design

### Tagging

Envelope-carrying transactions MUST have a [SPS-50 header.](https://www.notion.so/1c5901ba000f80608cf8fdd9781666db?pvs=21) The total size of all payloads in an envelope-carrying transaction SHOULD be at least 126 bytes as otherwise it would be more efficient to pass it in the aux field in the [SPS-50 header](https://www.notion.so/1c5901ba000f80608cf8fdd9781666db?pvs=21). The total size of all payloads in an envelope carrying transaction MUST be less than 395 kilobytes in order to be comfortably below the 400 kilobyte transaction size standardness limit.

### Chunking

Bitcoin enforces a 520 byte stack element size limit. A script containing a pushop that pushes more than 520 bytes is always considered malformed, even if in an unexecuted branch. Therefore, all payloads longer than 520 bytes MUST be chunked as a series of 520 byte chunks following by a final chunk containing the remaining bytes.

**Example:** 30 byte payload → 1 chunk of 30 bytes

**Example:** 1050 byte payload → 3 chunks of 520 bytes, 520 bytes, 10 bytes

### Envelope

The envelope has an extremely simple packaging structure. We describe an always-untaken conditional block and encode the payloads chunks as a series of pushops. Each chunk is pushed with an appropriate PUSHDATA op. This has a minimal overhead (2-3 bytes per chunk). No other tagging is required here as it is assumed to exist in the transaction header.

```rust
OP_FALSE
OP_IF
  <chunk_0>
  ...
  <chunk_n>
OP_ENDIF
```

### Envelope container

To make a safe script, we also have to specify a container for an envelope. If defined by the transaction type, it is valid to sequentially encode multiple envelopes in a single input for a multi-envelope container. A producer MUST NOT try to conflate unrelated envelopes into a transaction if there’s not a well-defined interpretation for this. In any case, we need some initial pubkey that controls the spend in order for it to be a safe script.

A consumer MAY recognize this pubkey and treat the input signature as transitively signing the contained envelopes. This would be useful in order to avoid putting a signature within the envelope(s).

```rust
<pubkey>
CHECKSIG
<envelope_0>
...
<envelope_n>
```

## Test vectors

// TODO

————————————————————————————————————————————————  
————————————————————————————————————————————————  
————————————————————————————————————————————————

# **SPS-65: Strata administration subprotocol (Transaction processing subsection)**

## Transaction Processing

### **Main Processing Function**

`process_txs` is defined as part of the Subprotocol trait in

```py
def process_txs(
    state: AdministrationState,
    txs: List[TxInputRef],
    anchor_pre: AnchorState,
    verified_aux_input: VerifiedAuxInput,
    relayer: MsgRelayer,
    params: AdministrationParams
):
    current_height = anchor_pre.chain_view.pow_state.last_verified_block.height + 1

    # Process ready updates first
    handle_pending_updates(state, relayer, current_height)

    # Process new transactions
    for tx in txs:
        action, vote = parse_tx_multisig_action_and_vote(tx)
        if action and vote:
            handle_action(state, action, vote, current_height, relayer)
```

### **Handling Pending Updates**

The `handle_pending_updates` function processes all queued updates that have reached their activation height. This ensures that time-delayed updates are executed in the correct order and at the appropriate time.

```py
def handle_pending_updates(
    state: AdministrationState,
    relayer: MsgRelayer,
    current_height: uint64
):
    """Process all queued updates that are ready for execution"""

    # Filter updates ready for execution
    ready_updates = []
    remaining_updates = []

    for update in state.queued:
        if update.activation_height <= current_height:
            ready_updates.append(update)
        else:
            remaining_updates.append(update)

    # Execute ready updates in order
    for update in ready_updates:
        execute_update(state, update, relayer)

    # Update queue with remaining updates
    state.queued = remaining_updates
```

### **Update Execution Logic**

```py
def execute_update(
    state: AdministrationState,
    update: QueuedUpdate,
    relayer: MsgRelayer
):
    """Execute a specific queued update"""

    match update.action:
        case MultisigUpdate():
            apply_multisig_update(state, update.action)
        case OperatorSetUpdate():
            apply_operator_set_update(state, update.action, relayer)
        case SequencerUpdate():
            # Sequencer updates should not be executed without queueing
            apply_sequencer_update(state, update.action, relayer)
        case VerifyingKeyUpdate():
            apply_verifying_key_update(state, update.action, relayer)
```

## **Action Handling**

The `handle_action` function processes incoming multisig actions, validates signatures, and either executes or queues updates based on their type.

```py
def handle_action(
    state: AdministrationState,
    payload: SignedPayload
    current_height: uint64,
    relayer: MsgRelayer
    max_seqno_gap: uint8,
):
    """Process a multisig action with aggregated signature"""

    match action:
        case MultisigAction.Update(_) as update_action:
            handle_update_action(state, payload, current_height, relayer, max_seqno_gap)
        case MultisigAction.Cancel(_) as cancel_action:
            handle_cancel_action(state, payload, max_seqno_gap)
```

### **Update Action Processing**

```py
def handle_update_action(
    state: AdministrationState,
    payload: SignedPayload,
    current_height: uint64,
    relayer: MsgRelayer,
    max_seqno_gap: uint8
):
    """Process an update proposal"""
    
    action = payload.action.update  # The UpdateAction inside the MultisigAction

    # Determine required authority based on update type
    required_authority = get_required_authority(action)

    # Validate signature against authority (includes seqno validation)
    verify_action_signature(authority, payload, max_seqno_gap)
    
    # Handle based on update type
    id = state.next_update_id
    match action:
        case SequencerUpdate():
            # Execute immediately
            apply_sequencer_update(state, action, relayer)
        case _:
            # Queue for delayed execution
            queue_update(state, action, current_height)
    state.next_update_id += 1
    
    # Advance sequence number to the payload's seqno (may skip values)
    authority.last_seqno = payload.seqno
```

### **Cancel Action Processing**

```py
def handle_cancel_action(
    state: AdministrationState,
    payload: SignedPayload,
    max_seqno_gap: uint8
):
    """Process an update cancellation"""
    cancel = payload.action.cancel  # The CancelAction inside the MultisigAction

    # Find the queued update to cancel
    update_to_cancel = None
    for update in state.queued:
        if update.id == cancel.target_id:
            update_to_cancel = update
            break

    if not update_to_cancel:
        raise UpdateNotFound("Update ID not found in queue")

    # Determine required authority (same as original update)
    required_authority = get_required_authority(update_to_cancel.action)
    verify_action_signature(authority, payload, max_seqno_gap)

    # Validate signature
    authority = get_authority(state, required_authority)
    
    # Remove from queue
    state.queued = [u for u in state.queued if u.id != action.update_id]
    
    # Advance sequence number to the payload's seqno (may skip values)
    authority.last_seqno = payload.seqno
```

## **Specific Action Implementations**

### **Multisig Configuration Updates**

```py
def apply_multisig_update(state: AdministrationState, action: MultisigUpdate):
    """Apply multisig configuration changes"""

    authority = get_authority(state, action.role)

    match action.config_update:
        case AddSigner() as add:
            if len(authority.config.keys) >= MAX_MULTISIG_KEYS:
                raise TooManySigners("Maximum signers exceeded")
            authority.config.keys.append(add.public_key)

        case RemoveSigner() as remove:
            if len(authority.config.keys) <= authority.config.threshold:
                raise InvalidThreshold("Cannot remove signer below threshold")
            authority.config.keys = [k for k in authority.config.keys if k != remove.public_key]

        case UpdateThreshold() as threshold:
            if threshold.new_threshold > len(authority.config.keys):
                raise InvalidThreshold("Threshold exceeds signer count")
            authority.config.threshold = threshold.new_threshold
```

### **Bridge Operator Updates**

```py
def apply_operator_set_update(
    state: AdministrationState,
    action: OperatorSetUpdate,
    relayer: MsgRelayer
):
    """Apply bridge operator set changes"""

    match action.update:
        case AddOperator() as add:
            # Relay to bridge subprotocol
            relayer.send_message(
                target_subprotocol=BRIDGE_SUBPROTOCOL_ID,
                message=BridgeMessage.AddOperator(add.operator_key)
            )

        case RemoveOperator() as remove:
            # Relay to bridge subprotocol
            relayer.send_message(
                target_subprotocol=BRIDGE_SUBPROTOCOL_ID,
                message=BridgeMessage.RemoveOperator(remove.operator_key)
            )
```

### **Sequencer Updates**

```py
def apply_sequencer_update(
    state: AdministrationState,
    action: SequencerUpdate,
    relayer: MsgRelayer
):
    """Apply sequencer public key changes"""

    # Relay to orchestration layer
    relayer.send_message(
        target_subprotocol=ORCHESTRATION_SUBPROTOCOL_ID,
        message=OLMessage.UpdateSequencer(action.new_public_key)
    )
```

### **Verifying Key Updates**

```py
def apply_verifying_key_update(
    state: AdministrationState,
    action: VerifyingKeyUpdate,
    relayer: MsgRelayer
):
    """Apply verifying key changes"""

    match action.key_type:
        case OrchestratorVK():
            # Update orchestration layer verification key
            relayer.send_message(
                target_subprotocol=ORCHESTRATION_SUBPROTOCOL_ID,
                message=OLMessage.UpdateVerifyingKey(action.new_key)
            )

        case BridgeVK():
            # Update bridge definition verification key
            relayer.emit_log(
                message=BridgeMessage.UpdateVerifyingKey(action.new_key)
            )
```

## **Validation and Helper Functions**

### **Authority Management**

```py
def get_required_authority(action: UpdateAction) -> uint8:
    """Determine which authority role is required for an action"""

    match action:
        case SequencerUpdate():
            return SEQUENCER_MANAGER_ROLE
        case MultisigUpdate() as multisig:
            # Authority manages its own configuration
            return multisig.role
        case OperatorSetUpdate() | VerifyingKeyUpdate():
            return ADMINISTRATOR_ROLE

def get_authority(state: AdministrationState, role: uint8) -> MultisigAuthority:
    """Retrieve authority configuration by role"""

    for authority in state.authorities:
        if authority.role == role:
            return authority

    raise AuthorityNotFound(f"Authority role {role} not configured")
```

### **Queue Management**

```py
def queue_update(
    state: AdministrationState,
    action: UpdateAction,
    current_height: uint64
):
    """Add an update to the execution queue.
    
    Note: The caller (handle_update_action) is responsible for incrementing
    next_update_id after this call.
    """

    if len(state.queued) >= MAX_QUEUED_UPDATES:
        raise QueueFull("Maximum queued updates exceeded")

    # Calculate activation height
    activation_height = current_height + state.confirmation_depth

    # Create queued update
    queued = QueuedUpdate(
        id=state.next_update_id,
        action=action,
        activation_height=activation_height
    )

    # Add to queue and increment ID counter
    state.queued.append(queued)
```

### **Signature and Sequence Number Validation**

```py
def verify_action_signature(
    authority: MultisigAuthority,
    payload: SignedPayload,
    max_seqno_gap: uint8
):
    """Validate seqno bounds and threshold signatures for a signed payload.

    The sequence number must be strictly greater than the last executed seqno
    and must not exceed last_seqno + max_seqno_gap. This allows non-sequential
    usage (e.g. if a transaction is dropped) while bounding the gap to prevent
    abuse.
    """

    # Seqno must be strictly greater than last executed
    if payload.seqno <= authority.last_seqno:
        raise InvalidSeqno()

    # Seqno must not jump too far ahead
    if payload.seqno > authority.last_seqno + max_seqno_gap:
        raise SeqnoGapTooLarge()
        
    # Compute sighash over (action, seqno)
    sighash = compute_sighash(payload.action, payload.seqno)

    # Verify threshold signatures against the sighash
    validate_threshold_signatures(authority, sighash, payload.signatures)

def compute_sighash(action: MultisigAction, seqno: uint64) -> Bytes32:
    """Compute the tagged message hash that signers must sign.

    sighash = SHA256(SHA256(tag) ‖ seqno_be ‖ sighash_payload)

    Uses BIP-340-style tagged hashing where:
    - tag = "strata/admin/<type_name>" (see Transaction Types table below)
    - seqno_be = 8-byte big-endian sequence number
    - sighash_payload = action-specific bytes (see Per-Type Details below)

    The tag provides domain separation per action type, preventing
    cross-type signature reuse. The seqno prevents replay attacks.
    """
    tag_hash = SHA256(action.sighash_tag())    # 32 bytes, precomputed per type
    seqno_bytes = seqno.to_be_bytes(8)         # 8 bytes, big-endian
    payload = action.sighash_payload()         # variable length, action-specific
    return SHA256(tag_hash || seqno_bytes || payload)

    
def validate_threshold_signatures(
    authority: MultisigAuthority,
    message_hash: Bytes32,
    signatures: SignatureSet
) -> bool:
    """Validate individual ECDSA signatures against authority threshold config"""

    # Check minimum threshold
    if len(signatures.signatures) < authority.config.threshold:
        return InsufficientSignatures

    # Check signer indices are valid and unique
    indices = [sig.index for sig in signatures.signatures]
    if len(set(indices)) != len(indices):
        raise DuplicateSignerIndex

    for indexed_sig in signatures.signatures:
        if indexed_sig.index >= len(authority.config.keys):
            raise InvalidSignerIndex

        # Recover public key from ECDSA signature
        expected_pubkey = authority.config.keys[indexed_sig.index]
        recovered_pubkey = ecdsa_recover(message_hash, indexed_sig.signature)
        
        if recovered_pubkey != expected_pubkey:
            raise InvalidSignature

    return True
```

### **Structure and flow according to implementation**

**Structure**

* The subprotocol state is `AdministrationSubprotoState`, defined [here](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/state.rs#L14C12-L14C39).  
* It consists of the queue of pending updates and different authorities (and update index).  
  * We currently have 2 authorities/roles, which are defined [above](https://www.notion.so/265901ba000f80e583d7ff093da6b369?pvs=21) (there should be another entity called “Alpen Administrator”), and present [here](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/primitives/src/roles.rs#L20).  
  * Authority is defined [here](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/authority.rs#L12): role, the list of [admin keys and threshold](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/crypto/src/multisig/config.rs#L12) and sequence number.  
* Right now we have 2 different types of admin txes: cancel a pending update, or update some protocol parameter, as [above](https://www.notion.so/265901ba000f80e583d7ff093da6b369?pvs=21).  
  * Admin change can either change the sequencer pk immediately or queue an update for 2016 blocks (which could be cancelled until executed).  
  * The different actions (cancel/update) are [here](https://github.com/alpenlabs/alpen/tree/82a4b32542d6c21f236ed19a9f3fc1c390bc15bc/crates/asm/txs/administration/src/actions), and updates are defined [here](https://github.com/alpenlabs/alpen/tree/82a4b32542d6c21f236ed19a9f3fc1c390bc15bc/crates/asm/txs/administration/src/actions/updates).

**Flow**

1. An admin msg is defined by [MultisigAction](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/txs/administration/src/actions/mod.rs#L22C10-L22C24) and posted in a bitcoin tx.  
2. The [`process_txs` function](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/subprotocol.rs#L71-L72) parses the tx and passes the `MultisigAction` [to `handle_action`](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/handler.rs#L82).  
3. [Within `handle_action`](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/handler.rs#L107) we [call `verify_action_signature`](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/authority.rs#L50) that checks the threshold signature with respect to the list of admin public keys.  
   1. This is where the sequence number is being verified: that the update (multisig action tx) contains the sequence number [as in the specific authority state](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/authority.rs#L56) ([link](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/authority.rs#L56)).  
4. `handle_action` then [updates the queue](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/handler.rs#L122) with the action (if the action is to be queued).  
5. We [associate an `update_id`](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/handler.rs#L113), which I think is only for the sake of cancellation(??).  
6. Once in queue [`handle_pending_updates` will take care of it](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/handler.rs#L22).  
   1. This is [called within `process_tx`](https://github.com/alpenlabs/alpen/blob/21d8802ce8aa8c1f0d689c38256e8b95563b7cdd/crates/asm/subprotocols/administration/src/subprotocol.rs#L67).

```
// https://alpenlabs.notion.site/External-copy-Relevant-block_payouts-transactions-367901ba000f80aa9217c51c8092b1ca
```

# [External copy] Relevant block_payouts transactions

The **Claim** transaction creates the output that is spent by the payout admin in the **Admin Block Payouts** transaction (aka `block_payouts` in the PRD, to be concise).

## Claim Transaction

The operator posts this transaction to start the challenge-response game.

**Inputs:**

- (4 + ω)ε using N/N.

**Outputs:**

- (claim contest connector) (3 + ω)ε locked in tap tree:
  - (Unspendable internal key)
  - For each `i` in `1..=ω` there is a separate tap leaf:
    - N/N and watchtower `i` signature.
  - N/N and relative timelock Δ<sub>Contest</sub>.
- (claim payout connector) ε locked in tap tree:
  - N/N (internal key).
  - Admin signatures (see below).
  - Preimage `unstaking`.
- 0 locked in operator signature (CPFP).

The script for **Admin signatures** looks as follows:

```rust
<admin key 1>
OP_CHECKSIG
<admin key 2>
OP_CHECKSIGADD
<admin key 3>
OP_CHECKSIGADD
# ...
<admin key M> # all admin keys
OP_CHECKSIGADD
<K> # threshold is pushed onto the stack
OP_EQUAL
```

## Admin Block Payouts Transaction

The admin posts this transaction to unilaterally block all payouts of the game.

**Inputs:**

- (claim payout connector) ε using tap leaf:
  - Admin signatures.
- Admin funds (malleable).

**Outputs:**

- Admin change (malleable).

This transaction is malleable, so the number of transaction inputs is unrestricted. In particular, a single Admin Block Payouts Transaction can spend **claim payout connectors** from multiple Claim Transactions at once. To ensure timely propagation, the transaction size should be kept within the standard transaction limit according to the latest Bitcoin Core release.

**Admin signatures** is a script that is defined in the Claim Transaction section above.


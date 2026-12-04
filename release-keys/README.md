# Release signing keys

This directory holds the **public** OpenPGP keys of the people authorized to sign releases of the
desktop application. Users import these keys to verify that a downloaded binary was published by the
project.

> **State at handover.** The only key here is `test-signer.asc`, a **test key** used to exercise the
> signing pipeline. It is not an authorized release key. Replace it with real signer keys before
> production, and do not treat a signature made with it as proof of authenticity.

## Trust model

Each release ships a `SHA256SUMS` manifest covering every platform artifact, plus one detached
signature **per signer**: `SHA256SUMS.<signer>.asc`. Verification is a manifest-and-keyring model (the
same approach used by Bitcoin Core, Tor, and Debian):

- **Single signer (D3):** one named person signs each release. This proves origin and integrity: the
  binary came from the project and was not tampered with.
- **Multiple signers (D7):** several people each attach their own signature, and users verify an M-of-N
  threshold, satisfying PRD NF-3 ("approved by multiple employees"). CI produces one signature;
  further signers attach theirs by hand.

The mechanism does not change between D3 and D7. D7 only adds more keys to this directory and more
`SHA256SUMS.<signer>.asc` files to the release.

> **Important:** each key here must be an individual's personal release key, not a shared "project
> key." A shared key would not provide the separation of authority that NF-3 requires and does not
> scale to multi-party signing.

## Adding a signer

1. The signer generates a key (keep the private key offline / in a hardware token):

   ```bash
   gpg --full-generate-key            # Ed25519 / RSA-4096 recommended
   gpg --armor --export <KEY_ID> > release-keys/<signer>.asc
   ```

2. Commit `release-keys/<signer>.asc` via PR. The PR review is the human gate that admits the key into
   the trust set. Remove `test-signer.asc` in the same PR once a real key is in place.

3. Configure the signing secrets so CI can sign with this key (one signer per the secrets below):

   - Repository secret `PGP_PRIVATE_KEY` — ASCII-armored private key
     (`gpg --armor --export-secret-keys <KEY_ID>`).
   - Repository secret `PGP_PASSPHRASE` — the key passphrase (omit if none).
   - Repository variable `PGP_SIGNER_ID` — short signer slug, e.g. `jane`. Produces
     `SHA256SUMS.jane.asc`. Defaults to `alpen` if unset.

Until `PGP_PRIVATE_KEY` is set, releases still publish `SHA256SUMS` (integrity) but no signature
(authenticity), and the release workflow logs a warning.

PGP covers the checksums only. Platform code signing (Apple Developer ID with notarization for macOS,
Authenticode for Windows) is separate and not configured yet.

## Verifying a release

See [`docs/external/verifying-releases.md`](../docs/external/verifying-releases.md).

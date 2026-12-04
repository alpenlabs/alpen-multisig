# Release Signing

**Satisfies: PRD §1.3** — Cryptographic verification of application binary

## Overview

Every release is signed using a manifest-and-keyring model, the same approach used by Bitcoin Core, Tor, and Debian. This provides both integrity and authenticity guarantees for end users.

## What Ships in a Release

Each release publishes:

- **Platform artifacts** — `.deb`, `.rpm`, `.AppImage` (Linux x86_64 and ARM), `.dmg` (macOS on Apple Silicon)
- **`SHA256SUMS`** — SHA-256 checksums of all artifacts (integrity verification)
- **`SHA256SUMS.<signer>.asc`** — Detached OpenPGP signature(s) over the manifest (authenticity verification), when a signing key is configured

## Signing Approach

The system signs a single `SHA256SUMS` manifest that covers every platform artifact, rather than signing each binary individually. This approach provides:

- **Unified coverage** — One signature covers all platform artifacts
- **Scalability** — Multiple signers can each attach their signature file (`SHA256SUMS.<signer>.asc`)
- **Standard verification** — Well-understood verification flow using standard tools

The design calls for **each signer's own key**, never a shared "project key". Each authorized signer keeps their own key pair, and the public keys are published in [`release-keys/`](../../release-keys/README.md).

## Current State

- **No real key yet.** The only key in `release-keys/` is `test-signer.asc`, a test key. It must be replaced by real signer keys before production.
- **Signing is optional in CI.** The release workflow signs with the `PGP_PRIVATE_KEY` / `PGP_PASSPHRASE` secrets and the `PGP_SIGNER_ID` variable. If the key secret is not set, it publishes `SHA256SUMS` without a signature and logs a warning.
- **Platform signing is not set up.** macOS builds are signed ad-hoc and not notarized. The Windows `.exe` has no Authenticode signature. Both need certificates from the client (Apple Developer ID, Authenticode).

To add a signer, follow [`release-keys/README.md`](../../release-keys/README.md).

## Multi-Signer Support

File names allow one `SHA256SUMS.<signer>.asc` per signer, so several signatures can sit side by side. CI produces one signature, with the key in its secrets. Further signers verify the release and attach their own signature by hand. Users can then check that the release was approved by several authorized signers.

## Verification

Users can verify both the integrity and authenticity of their download:

```bash
# Import authorized signing keys
gpg --import release-keys/*.asc

# Verify the signature on the manifest
gpg --verify SHA256SUMS.<signer>.asc SHA256SUMS

# Verify the downloaded artifact against the manifest
sha256sum --ignore-missing -c SHA256SUMS
```

See [Verifying Releases](./verifying-releases.md) for detailed verification instructions.

## Related Documents

- [Verifying Releases](./verifying-releases.md) — Step-by-step verification guide
- [Reproducible Builds](./reproducible-builds.md) — Independent build verification
- [Build and Release Process](./build-and-release-process.md) — Overview of the release pipeline

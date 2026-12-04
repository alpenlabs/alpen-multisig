# Verifying a Release

**Satisfies: PRD §1.3** — Cryptographic verification of application binary

Every release publishes a `SHA256SUMS` manifest and, when a signing key is configured in CI, a
detached signature `SHA256SUMS.<signer>.asc`. Verifying gives you two guarantees:

1. **Integrity** — the file you downloaded is bit-for-bit what the project published
   (via the SHA-256 checksum).
2. **Authenticity** — the manifest was signed by an authorized release signer
   (via the OpenPGP signature).

> **State at handover.** No real release key is configured yet. The only key in `release-keys/` is
> `test-signer.asc`, a test key, and current releases may have no `.asc` file. A signature made with the
> test key proves nothing about authenticity. Until real signer keys are published, only step 4
> (integrity against the manifest) applies.

> Verify the **signature on the manifest first**, then check your download against the
> manifest. Checking a checksum without verifying the signature proves nothing — an
> attacker who swaps the binary can swap the checksum too.

## 1. Import the Signing Keys

The authorized public keys are published in the [`release-keys/`](https://github.com/alpenlabs/alpen-multisig/tree/main/release-keys/) directory of the project repository. Import them once:

```bash
gpg --import release-keys/*.asc
```

## 2. Download the Release Files

From the GitHub Release, download:

- the artifact for your platform (`.deb`, `.rpm`, `.AppImage`, `.dmg` or `.exe`),
- `SHA256SUMS`,
- `SHA256SUMS.<signer>.asc` (one or more).

Put them in the same directory.

## 3. Verify the Signature on the Manifest

```bash
gpg --verify SHA256SUMS.<signer>.asc SHA256SUMS
```

Expect `Good signature from "<signer name>"`. A `WARNING: This key is not certified
with a trusted signature` note is normal unless you have locally signed the key — what
matters is that the key fingerprint matches the one published in `release-keys/`.

When multiple signatures are present, verify each one and confirm the required
number of distinct, authorized signers.

## 4. Verify Your Download Against the Manifest

```bash
sha256sum --ignore-missing -c SHA256SUMS
```

Expect `OK` next to the file you downloaded. `--ignore-missing` lets you check only the
artifact for your platform without downloading the others.

On macOS, use `shasum -a 256 --ignore-missing -c SHA256SUMS`. On Windows, compare the output of
`Get-FileHash desktop-app-x86_64-windows.exe` (PowerShell) with its line in `SHA256SUMS`.

The macOS app is not notarized and the Windows `.exe` has no Authenticode signature, so the operating
system warns on first launch. That warning is expected and is not a substitute for these checks.

If either step fails, **do not run the binary** — re-download or report it.

## 5. (Optional) Reproduce the Build Yourself

The signed manifest also covers `REPRODUCIBLE-DIGESTS.txt`, the SHA-256 of the release binary and
frontend bundle. To independently rebuild from source and confirm those digests match bit-for-bit,
see [Reproducible Builds](./reproducible-builds.md).

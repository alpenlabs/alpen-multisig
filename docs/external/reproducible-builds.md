# Reproducible Builds

**Satisfies: PRD §1.2** — Builds must be reproducible

This document describes how an independent party can rebuild the desktop application from source and confirm it matches a published release.

The application builds are [reproducible](https://reproducible-builds.org/docs/definition/): rebuilding from the same source yields a bit-for-bit identical artifact.

## What Is Verified

Reproducibility is asserted at the layer where the trust actually lives — **the code that runs** — not the OS installer wrappers:

| Layer | Artifact | Reproducible? |
|---|---|---|
| **Tier 1** | `desktop-app` binary as shipped in each package (.deb, .rpm, AppImage, macOS .app) + Vite `dist/` frontend | **Yes — verified, bit-for-bit** |
| Tier 2 | `.deb` / `.rpm` / AppImage installer wrappers | Partial — wrapper metadata may not be deterministic |
| Tier 3 | macOS `.dmg` | Partial — the `.dmg` wrapper is not claimed reproducible. The binary inside the `.app` is Tier 1 while the signature is ad-hoc, because ad-hoc signing is deterministic. An Apple Developer ID signature with a secure timestamp, and notarization, would not be |

A verifier rebuilds and compares the **binary** and **frontend** digests. `tauri build` patches the binary differently for each package type, so the reference lists one binary digest per package: `binary(deb)`, `binary(rpm)` and `binary(appimage)` for each Linux architecture, and `binary(app)` for macOS (the binary inside the ad-hoc signed `.app`). The installer files are covered for integrity by the signed `SHA256SUMS` manifest but are not claimed to be bit-for-bit reproducible.

## How Determinism Is Achieved

Three controls make Tier 1 deterministic:

1. **Pinned toolchain & dependencies** — `rust-toolchain.toml` pins the exact `rustc`; `Cargo.lock` and `package-lock.json` pin the full dependency graph; `.nvmrc` pins the exact Node version used for the frontend.

2. **`trim-paths`** — `[profile.release] trim-paths = true` (root `Cargo.toml`) strips the absolute build paths (checkout and dependency paths) that the compiler adds, and the app code embeds no build paths of its own, so output does not depend on *where* it was built.

3. **`SOURCE_DATE_EPOCH`** — set to the release commit's committer timestamp, fixing every embedded build timestamp. The release workflow exports it; the verification script below derives the same value from the checked-out commit.

## Verifying a Published Release

From a **clean checkout of the exact release tag**:

```bash
git checkout vX.Y.Z          # the tag you are verifying

# Download the release reference (and, ideally, verify its PGP signature first —
# REPRODUCIBLE-DIGESTS.txt is covered by the signed SHA256SUMS; see
# Verifying Releases).
gh release download vX.Y.Z --pattern 'REPRODUCIBLE-DIGESTS.txt'

scripts/verify-reproducible-build.sh REPRODUCIBLE-DIGESTS.txt
```

On Linux the script also needs `dpkg-deb` and `bsdtar` to read the rebuilt packages (Debian/Ubuntu: `sudo apt install libarchive-tools`).

The script sets `SOURCE_DATE_EPOCH`, rebuilds the Tauri bundle, computes the binary and frontend digests, and checks them against the reference. On Linux it hashes the binary inside each rebuilt package; on macOS it ad-hoc signs the rebuilt `.app` the same way the release workflow does, then hashes the binary inside it. Expected output on Linux ends with:

```
OK   binary(deb) digest matches the published reference
OK   binary(rpm) digest matches the published reference
OK   binary(appimage) digest matches the published reference
OK   frontend digest matches the published reference
```

On macOS:

```
OK   binary(app) digest matches the published reference
OK   frontend digest matches the published reference
```

### Tying Reproducibility to the Signature

`REPRODUCIBLE-DIGESTS.txt` is one of the files listed in `SHA256SUMS`, which is PGP-signed during the release when a signing key is configured (see [Release Signing](./release-signing.md)). Verifying the signature over `SHA256SUMS` and then `sha256sum -c SHA256SUMS` proves the reproducibility reference itself was not tampered with — so a matching local rebuild ties back to a signed anchor.

## If a Digest Does Not Match

A mismatch means some non-determinism leaked in. Explain it with [`diffoscope`](https://diffoscope.org/) against the binary from the published package of the same type (for example `usr/bin/desktop-app` from the published `.deb`, or `Contents/MacOS/desktop-app` from the `.app` in the published `.dmg`):

```bash
diffoscope published/desktop-app rebuilt/desktop-app
```

Common causes: a different toolchain or Node version (re-check `rust-toolchain.toml` / `.nvmrc`), a dirty working tree, or a cross-distro difference in the system `cc`/glibc used for C dependencies — reproducibility is only guaranteed relative to the recorded CI build environment for the target architecture in `.github/workflows/release.yml`.

## Known Limits

- The macOS `.dmg` wrapper is **out of scope** for bit-for-bit; the binary inside its `.app` is in scope while the signature is ad-hoc.
- macOS rebuilds match only with the same Xcode and linker as the CI runner (`macos-latest`). A rebuild of v0.5.0-rc.1 on a newer macOS produced a different binary before signing, so a matching macOS rebuild outside CI is not yet confirmed. Ad-hoc re-signing itself is repeatable: re-signing the published `.app` leaves its binary unchanged.
- Installer-wrapper reproducibility depends on `tauri-bundler` honoring `SOURCE_DATE_EPOCH` and may need `strip-nondeterminism` post-processing.
- Cross-distro rebuilds may differ at the binary level due to the system `cc`/glibc; match the recorded build environment for an exact comparison.

## Related Documents

- [Verifying Releases](./verifying-releases.md) — PGP signature and `SHA256SUMS` verification

# Build and Release Process

**Satisfies: PRD §1.1, §1.2, §1.3, §1.4** — Cross-platform builds, reproducibility, signing, and installation

## Overview

This document describes the build, packaging, signing, and distribution process for the Strata Multisig desktop application. The release pipeline produces trustworthy, installable binaries for all supported platforms with cryptographic verification capabilities.

## Supported Platforms

| Platform | Artifact | Installation |
|----------|----------|--------------|
| **Linux (Debian/Ubuntu), x86_64 and ARM** | `.deb` | `dpkg -i` or double-click |
| **Linux (RPM-based), x86_64 and ARM** | `.rpm` | `rpm -i` or package manager |
| **Linux (Universal), x86_64 and ARM** | `.AppImage` | Double-click or `chmod +x` then run |
| **macOS (Apple Silicon)** | `.dmg` | Drag to Applications |

Windows and Intel Macs have no installer in this release.

## System Requirements

- **OS:** Latest LTS release of Debian Linux, macOS, or Windows
- **RAM:** 8 GB minimum
- **CPU:** 2 cores, 4 threads
- **Storage:** 1 TB SSD
- **Network:** 20 Mbps internet connection

## Build Pipeline

The release pipeline is automated via GitHub Actions and triggered on version tags (`v*`). The pipeline:

1. **Builds** the Tauri application from source on each target platform
2. **Packages** the application for each platform. Windows is cross-compiled on Linux and ships as a bare `.exe`
3. **Generates** checksums (`SHA256SUMS`) for all artifacts
4. **Signs** the checksums with the PGP key in the CI secrets. If the secret is not set, it publishes the checksums unsigned, with a warning
5. **Publishes** reproducible build digests (`REPRODUCIBLE-DIGESTS.txt`)
6. **Creates** a GitHub Release with all artifacts and verification files

## Release Artifacts

Each release includes:

- Platform-specific installers: `.deb`, `.rpm` and `.AppImage` for Linux x86_64 and ARM, `.dmg` for macOS on Apple Silicon
- `SHA256SUMS` — SHA-256 checksums of all artifacts
- `SHA256SUMS.<signer>.asc` — Detached PGP signature, only when the signing secret is set
- `REPRODUCIBLE-DIGESTS.txt` — SHA-256 digests of the binary and frontend bundle for reproducibility verification

## Reproducible Builds

The application supports reproducible builds at the binary and frontend level. An independent party can rebuild from source and verify bit-for-bit identity with the published release.

**What is reproducible:**
- The Rust binary (`target/release/desktop-app`)
- The frontend bundle (`dist/`)

**What is not reproducible:**
- Installer wrappers (`.deb`, `.rpm`, `.AppImage`) — wrapper metadata may not be deterministic
- The macOS `.dmg` — the signature is not deterministic; reproduce the unsigned `.app` payload instead
- The Windows `.exe`

See [Reproducible Builds](./reproducible-builds.md) for verification instructions.

## Release Signing

Releases are signed with OpenPGP: CI signs the `SHA256SUMS` manifest. The design calls for each signer to use their own key, and several signatures can be attached to one release.

**State at handover:**

- **PGP.** No real release key is set up. The only key in `release-keys/` is `test-signer.asc`, a test key. Until a real key is in the CI secrets, releases ship without a signature.
- **macOS.** The app is signed ad-hoc and not notarized, because no Apple Developer ID is configured. Gatekeeper blocks the first launch; open it with right-click > Open.
- **Windows.** The `.exe` has no Authenticode signature, so SmartScreen warns on first launch.

**Before production:** real PGP release keys, an Apple Developer ID (signing and notarization), and an Authenticode certificate.

See [Release Signing](./release-signing.md) for details on the signing approach and [Verifying Releases](./verifying-releases.md) for verification instructions.

## Installation

### Linux

**Debian/Ubuntu:**
```bash
sudo dpkg -i Strata.Multisig_*_amd64.deb    # x86_64
sudo dpkg -i Strata.Multisig_*_arm64.deb    # ARM
```

**RPM-based:**
```bash
sudo rpm -i Strata.Multisig-*.x86_64.rpm    # x86_64
sudo rpm -i Strata.Multisig-*.aarch64.rpm   # ARM
```

**AppImage** (use `_aarch64` instead of `_amd64` on ARM):
```bash
chmod +x Strata.Multisig_*_amd64.AppImage
./Strata.Multisig_*_amd64.AppImage
```

### macOS

Open the `.dmg` file and drag the application to the Applications folder. Because the app is not notarized, open it the first time with right-click > Open.

## Verification

After downloading a release, verify both integrity and authenticity:

```bash
# Import authorized signing keys
gpg --import release-keys/*.asc

# Verify the signature
gpg --verify SHA256SUMS.<signer>.asc SHA256SUMS

# Verify the checksum
sha256sum --ignore-missing -c SHA256SUMS
```

See [Verifying Releases](./verifying-releases.md) for complete verification instructions.

## Related Documents

- [Verifying Releases](./verifying-releases.md) — Step-by-step verification guide
- [Reproducible Builds](./reproducible-builds.md) — Independent build verification
- [Release Signing](./release-signing.md) — Signing approach and multi-signer support

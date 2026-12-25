> **Outdated** — Proposal access, send checks and manual fallback. See [ASM admin local database](../specs/asm-admin-local-database.md).

# Security Review Summary

**Satisfies: Proposal §Deliverables** — Security review of signing integration and authentication

## Overview

This document summarizes the internal security review of the Strata Multisig application. The review focused on the signing integration layer and the authentication flow, and covered code analysis, threat modeling and validation of security controls. The implementation notes below reflect v0.5.0-rc.1. The working threat model is in [`docs/operations/threat-model.md`](../operations/threat-model.md).

## Review Scope

### Components Reviewed

1. **Signing Integration Layer**
   - The ASM signing message (`SigningMessage::for_action`) and Bitcoin message signing (`signMessage`, BIP-137)
   - Hardware wallet integration (Trezor/Ledger)
   - Commit/reveal transaction construction and encoding (SPS-50/51)

2. **Authentication Flow**
   - Challenge-response sign-in with the signer's Admin ID key
   - Bearer session tokens bound to one authority
   - Session management and expiration

3. **Key Management**
   - Private key isolation (hardware wallet boundary)
   - The per-broadcast envelope key
   - Isolation of hardware signer keys from application memory and logs

4. **API Security**
   - Input validation
   - Authorization checks
   - Rate limiting considerations
   - Error handling and information disclosure

## Security Architecture

### Key Principles

1. **Private keys never leave the hardware wallet (production path)**
   - All governance signing and fee-wallet signing happen on the device (Trezor/Ledger).
   - The application never has access to the signer's private keys in production.
   - Software key material also exists on these paths:
     - **Envelope key.** Each broadcast generates a fresh random envelope key for the commit/reveal pair. It stays in memory, is never persisted, and is never derived from a seed.
     - **Development signer (`MnemonicPsbtSigner`).** It exists for regtest, testnet and signet testing only. It is refused on mainnet (`allowed_on`). Its IPC is off in release builds unless `ALLOW_DEV_MNEMONIC_SIGNING` is set.

2. **Backend is coordination only**
   - It does not enforce protocol validity rules of its own; the ASM does.
   - It cannot forge signatures or bypass threshold requirements: the ASM verifies every signature when processing the reveal.
   - Offline survivability: signers can build, sign and broadcast without the backend (manual fallback).

3. **Authority isolation**
   - Each multisig authority has an independent signer set.
   - A session token is bound to one authority. Another authority's proposal detail returns `404`. Writes and the additional-broadcast pre-check return `401`.

4. **Deterministic protocol compliance**
   - Signing messages and SSZ encodings come from the upstream Alpen/Strata crates, pinned at `v0.5.0-rc.1`.
   - Governance signature checks use the ASM signing message and secp256k1.

## Findings

### Strengths

1. **Hardware wallet security boundary**
   - Hardware signers retain their private keys throughout signing.
   - Trezor displays the governance message. Ledger can display its hash, which the signer compares against the app.
   - The Admin ID can be verified on the device screen.

2. **Protocol compliance**
   - The official Alpen/Strata protocol crates are used for encoding, the signing message and threshold verification.
   - SSZ encoding is tested for byte-level compatibility.

3. **Session security**
   - Sign-in uses a one-time challenge with a 2-minute lifetime, which prevents replay.
   - The ASM supplies current signer membership at sign-in and when the coordinator verifies an update, cancel or approval signature. The desktop keeps the session token in Rust and uses it only with the issuing URL.
   - Sessions are bounded (24 hours by default), authority-scoped, and can be ended with `/auth/logout`.

4. **Input validation**
   - Hex and SSZ payloads are decoded with explicit errors, and actions are checked against the session's authority.
   - New cancels bind the decoded target update and queue ID. Broadcast progress requires well-formed txids and the node must confirm a matching reveal before the coordinator records confirmation.

5. **Error handling**
   - Internal errors return a generic message.
   - Proposal detail reads hide proposals owned by another authority.


## Threat Model

### Threats Mitigated

| Threat | Mitigation | Status |
|--------|------------|--------|
| Private key theft | Hardware wallet isolation | **Mitigated** |
| Signature forgery | ASM threshold verification when processing the reveal | **Mitigated** |
| Replay attacks | Sequence numbers and network in the signed message; one-time sign-in challenges | **Mitigated** |
| Cross-authority access | Authority-scoped sessions | **Mitigated** |
| Malicious backend | ASM verification; offline fallback path | **Mitigated** |
| Unauthorized signing | On-device display of the signing message | **Mitigated** |

### Threats Requiring Additional Controls

| Threat | Current Status | Recommendation |
|--------|----------------|----------------|
| Man-in-the-middle | The orchestrator serves plain HTTP; TLS depends on the reverse proxy | Terminate TLS at the proxy; never expose port 3000 directly |
| API abuse (DoS) | No rate limiting | Add rate limiting |
| Removed signer retains session access | Until logout or expiry, the token can still read and make coordination requests. Each stored signature must verify for a current member. | Re-check membership on the write endpoints that store no signature; choose `AUTH_SESSION_TTL_MS` for the deployment. |
| Supply chain attacks | `SHA256SUMS` PGP signing is optional (skipped if the CI secret is unset), and only a test key is published. macOS builds are ad-hoc signed and not notarized. | Set up real release keys and platform signing; verify releases before use |
| Hardware wallet firmware vulnerabilities | Device manufacturer responsibility | Keep firmware updated |
| Social engineering | User education required | Clear signing prompts (in place) |

## Compliance with PRD Requirements

| Requirement | Implementation | Verified |
|-------------|----------------|----------|
| PRD §3.2.1 — Hardware wallet support | Trezor and Ledger integration | Yes |
| PRD §3.2.2 — Address derivation | Admin ID at BIP-84 `m/84'/0'/73'/0/0` (`m/84'/1'/73'/0/0` on Ledger off mainnet); Admin Wallet at BIP-86 `m/86'/0'/73'` | Yes |
| PRD §3.2.4 — On-device verification | Signing message and Admin ID displayed on device | Yes |
| PRD §3.3 — Nonce authentication | One-time challenge signed with the Admin ID key | Yes |
| PRD §3.3.1 — Signer verification | ASM signer-set membership checked at sign-in | Yes |
| Backend PRD §3 — Authority isolation | Sessions bound to one authority | Yes |
| Backend PRD §3 — Session model | Bearer token with bounded validity (24 h default) | Yes, with the limits above |

## Recommendations

### Before Production Deployment

1. **Commission external security audit**
   - Engage an independent security firm.
   - Focus on signing integration and authentication.
   - Review the protocol compliance implementation.

2. **Set up release signing**
   - Real PGP release keys.
   - Apple Developer ID for macOS signing and notarization.

3. **Enhance audit logging**
   - Log all signing operations.
   - Track session creation and expiration.
   - Monitor for suspicious patterns.

4. **Update hardware wallet firmware**
   - Ensure all supported devices run the latest firmware.
   - Test compatibility with new firmware versions.

### Ongoing Maintenance

1. **Monitor upstream protocol changes**
   - Track Alpen/Strata crate updates.
   - After a pin bump, follow [Resetting state after an ASM pin bump](../operations/asm-pin-bump-reset.md).
   - Validate SSZ encoding and signing-message compatibility.

2. **Regular security reviews**
   - Quarterly internal security reviews.
   - Annual external audits.
   - An incident response plan.

3. **Hardware wallet compatibility testing**
   - Test with new device models.
   - Validate firmware updates.
   - Update the compatibility matrix.

## Conclusion

Strata Multisig keeps signer keys on the hardware device and shows signers a readable message before they sign. The ASM verifies governance signatures when processing the reveal. A signer can use the manual flow if the coordinator withholds a proposal.

Before production, address the following, all listed above:
- the external audit;
- rate limiting;
- audit logging;
- session lifetime for remaining coordination access;
- release and platform signing.

## Related Documents

- [Architecture Overview](./architecture-overview.md) — System design and security boundaries
- [API Reference](./api-reference.md) — Authentication and authorization details
- [Handoff § Security posture](./handoff.md#7-security-posture) — Known issues at handover
- [Setup Guide](./setup-guide.md) — Secure installation and configuration

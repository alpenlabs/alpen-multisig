---
description: React frontend conventions for multisig desktop flows
paths:
  - "desktop-app/src/**/*.{ts,tsx}"
---

# React Frontend Patterns

## Architecture by Domain

- Organize frontend code by feature context under `desktop-app/src/domain/<feature>/`
- Keep `desktop-app/src/screens/` as route roots only (entry point for each route)
- Keep `desktop-app/src/components/` for shared branding/design-system primitives only
- Keep feature-specific UI in `desktop-app/src/domain/<feature>/components/`
- Keep feature state and side effects in `desktop-app/src/domain/<feature>/hooks/`
- Keep feature type/model mapping near the feature context (`model/`, `services/`, or equivalent)

## Component and State Design

- Use function components and declarative JSX
- Keep visual components presentational: receive prepared props and emit intent through callbacks
- Move reusable logic and state orchestration into hooks (`use*`) for wallet, session, and proposal flows
- Prefer explicit state machines/reducers for lifecycle-heavy screens (Pending, Approved, Past, Expired, Canceled)
- Keep multisig authority context explicit in state to prevent cross-authority data leakage in the UI
- Prefix handlers with `handle` and keep side effects in well-scoped `useEffect` cleanup blocks

## Styling

- Use Tailwind CSS utility classes as the default styling approach in `desktop-app/src/**/*.{ts,tsx}`
- Prefer composing Tailwind utility classes over adding feature-local CSS, except for global branding tokens/styles

## Separation of Responsibilities

- Screens compose routes: call domain hooks, wire handlers, and render domain/global components
- Domain hooks own state, async effects, validation, and DTO-to-view-model mapping
- Presentational components do not call APIs directly or implement business rules
- Keep transport concerns at boundaries; do not leak backend payload shapes into presentational props

## What Goes Where (Quick Reference)

- `screens/*`: route-level composition only
- `domain/<feature>/components/*`: UI specific to a single feature context
- `domain/<feature>/hooks/use*.ts`: stateful business flow and side effects for that feature
- `components/*`: shared UI primitives and branded reusable building blocks
- `domain/<feature>/services/*`: typed adapters/use-case calls for external communication

## Product Flow Requirements

- Preserve the required navigation flow: wallet connect -> address select -> multisig select -> nonce sign auth -> multisig dashboard
- Always show signer-visible quorum progress (`collected / required`) for pending actions
- Support copy/paste signature workflows with clear validation and failure feedback
- Keep approved/pending/past views distinct and consistent with backend lifecycle semantics
- Surface expiry windows and countdowns where the spec requires time-bounded actions

## Security and UX Constraints

- Never expose private keys or signing internals in UI state, logs, or persisted storage
- Require clear authority labeling on every action form and details view
- Show explicit errors for invalid signature, non-signer access, and authority mismatch cases
- Prefer deterministic, reviewable payload summaries before hardware-wallet signing prompts
- Keep fee inputs and broadcast actions explicit, especially for `block_payout` and send flows

## Integration Practices

- Keep API adapters typed and separate from presentation components
- Normalize server data at boundaries and avoid leaking transport shapes through the component tree
- Add component/integration tests for wallet/auth transitions and authority-scoped visibility
- Prefer accessibility-friendly controls and descriptive action labels for high-stakes operations

Follow [Proposal state comes from the ASM](../../docs/specs/proposal-lifecycle-seqno-truth.md#proposal-state-comes-from-the-asm) when changing proposal reads, signing, sending or cancellation.

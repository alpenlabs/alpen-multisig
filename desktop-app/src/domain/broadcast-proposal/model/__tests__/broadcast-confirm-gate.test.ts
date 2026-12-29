// isBroadcastConfirmDisabled — the "Confirm & Send" gate, shared by the send-proposal and
// send-cancel screens.
//
// Regression net for issue #484: the cancel screen rendered BroadcastDetailsCard without
// `adminWalletInfo`, so the gate saw `undefined`, matched `adminWalletInfo == null`, and the
// button was disabled forever — a queued update could never be cancelled from the UI.

import assert from 'node:assert/strict'
import { isBroadcastConfirmDisabled, broadcastFailure, fundingSignerMismatch } from '../broadcast-proposal.ts'
import type { BroadcastConfirmGateInput } from '../broadcast-proposal.ts'

/** Everything green: funded wallet, signing available, nothing in flight. */
const enabled: BroadcastConfirmGateInput = {
	previewCurrent: true,
	isBroadcasting: false,
	canSign: true,
	targetQueued: true,
	adminWalletInfo: { balanceSats: 50_000 },
}

function gate(overrides: Partial<BroadcastConfirmGateInput>): boolean {
	return isBroadcastConfirmDisabled({ ...enabled, ...overrides })
}

// ── Enabled ──────────────────────────────────────────────────────────────────

assert.equal(gate({}), false, 'funded + canSign + queued target must enable the button')
assert.equal(gate({ targetQueued: null }), false, 'targetQueued null (not checked yet) must not block')
assert.equal(
	gate({ targetQueued: undefined }),
	false,
	'targetQueued undefined (send-proposal screen, no cancel target) must not block',
)
assert.equal(gate({ adminWalletInfo: { balanceSats: 1 } }), false, 'any non-zero balance is enough to try')

// ── Disabled ─────────────────────────────────────────────────────────────────

assert.equal(gate({ isBroadcasting: true }), true, 'no double submit while a broadcast is in flight')
assert.equal(gate({ previewCurrent: false }), true, 'waiting for a new fee preview must block')
assert.equal(gate({ canSign: false }), true, 'signing unavailable must block')
assert.equal(gate({ targetQueued: false }), true, 'a cancel whose target left the ASM queue must block')
assert.equal(gate({ adminWalletInfo: { balanceSats: 0 } }), true, 'an unfunded admin wallet cannot pay the commit')
assert.equal(gate({ raising: true, adminWalletInfo: { balanceSats: 0 } }), false, 'a raise can use locked coins')
assert.equal(gate({ raising: true, previewCurrent: false }), true)
assert.equal(gate({ raising: true, canSign: false }), true)
assert.equal(gate({ raising: true, isBroadcasting: true }), true)
assert.equal(gate({ adminWalletInfo: null }), true, 'wallet info still loading must block')
assert.equal(gate({ adminWalletInfo: undefined }), true, 'wallet info unavailable must block')

console.log('isBroadcastConfirmDisabled: gate truth table OK')

assert.ok(fundingSignerMismatch('ledger', 'mnemonic'))
assert.ok(fundingSignerMismatch('trezor', 'none'))
assert.ok(!fundingSignerMismatch('ledger', 'hardware'))
assert.ok(!fundingSignerMismatch('mnemonic', 'mnemonic'))

const rejected = {
	code: 'broadcast_failed',
	message: 'Reveal rejected',
	commitTxHex: '0200',
	revealTxHex: '0201',
	childTxHex: '0202',
}
assert.deepEqual(broadcastFailure(JSON.stringify(rejected)), rejected)
assert.equal(broadcastFailure(JSON.stringify({ ...rejected, revealTxHex: '' })), null)
assert.equal(broadcastFailure('Insufficient funds'), null)

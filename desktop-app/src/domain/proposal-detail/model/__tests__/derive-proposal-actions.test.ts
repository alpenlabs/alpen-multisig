import assert from 'node:assert/strict'
import { deriveProposalActions } from '../derive-proposal-actions'
const bundle = { status: 'approved' as const, signedBy: ['02aa'], isCancelable: false, target: null }
const staleCancel = { ...bundle, target: { updateId: 0, actionHex: '0100', queued: false } }

assert.ok(!deriveProposalActions(bundle, null).canSign)
assert.ok(!deriveProposalActions(staleCancel, '02bb').canSign)
assert.ok(!deriveProposalActions(staleCancel, '02bb').canBroadcast)
assert.ok(deriveProposalActions(bundle, '02bb').canSign)
assert.ok(!deriveProposalActions(bundle, '02AA').canSign)
assert.ok(deriveProposalActions(bundle, '02aa').canBroadcast)
assert.ok(!deriveProposalActions({ ...bundle, status: 'pending' }, '02bb').canBroadcast)
assert.ok(deriveProposalActions({ ...bundle, status: 'awaiting_enactment', isCancelable: true }, '02bb').canCancel)
for (const status of [
	'expired',
	'superseded',
	'enacted',
	'canceled',
	'outcome_unknown',
	'awaiting_enactment',
] as const) {
	const actions = deriveProposalActions({ ...bundle, status }, '02bb')
	assert.ok(!actions.canSign && !actions.canBroadcast)
}

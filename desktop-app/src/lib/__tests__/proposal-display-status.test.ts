import assert from 'node:assert/strict'
import {
	proposalDisplayStatus,
	showsActivationCountdown,
	isTerminalProposalStatus,
	outcomeExplanation,
} from '../proposal-status'

for (const status of [
	'pending',
	'approved',
	'awaiting_enactment',
	'expired',
	'superseded',
	'enacted',
	'canceled',
	'outcome_unknown',
] as const) {
	assert.equal(proposalDisplayStatus({ status, actionType: 'defcon_3' }), status)
	assert.equal(
		proposalDisplayStatus({ status, actionType: 'defcon_1' }),
		status === 'approved' ? 'quorum_reached' : status,
	)
	assert.equal(showsActivationCountdown({ status, activationHeight: 10 }), status === 'awaiting_enactment')
	assert.equal(isTerminalProposalStatus(status), !['pending', 'approved', 'awaiting_enactment'].includes(status))
}
assert.match(outcomeExplanation({ status: 'outcome_unknown', actionType: 'vk_update' }, false) ?? '', /could not read/)
assert.match(
	outcomeExplanation({ status: 'superseded', actionType: 'safe_harbor_address_update' }, true) ?? '',
	/frozen/,
)

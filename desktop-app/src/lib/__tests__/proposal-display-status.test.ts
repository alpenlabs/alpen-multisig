import assert from 'node:assert/strict'
import {
	proposalStatusStyle,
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
	const verified = proposalStatusStyle({ status, actionType: 'defcon_3', unverified: false, finalIn: null })
	assert.equal(verified.label.toLowerCase().replace(' ', '_'), status)
	assert.equal(
		proposalStatusStyle({ status, actionType: 'defcon_1', unverified: false, finalIn: null }).label,
		status === 'approved' ? 'Quorum reached' : verified.label,
	)
	assert.equal(showsActivationCountdown({ status, activationHeight: 10 }), status === 'awaiting_enactment')
	assert.equal(isTerminalProposalStatus(status), !['pending', 'approved', 'awaiting_enactment'].includes(status))
}
assert.match(
	outcomeExplanation({ status: 'outcome_unknown', actionType: 'vk_update', unverified: false }, false) ?? '',
	/could not read/,
)
assert.match(
	outcomeExplanation({ status: 'superseded', actionType: 'safe_harbor_address_update', unverified: false }, true) ?? '',
	/frozen/,
)

// If an outcome comes from the coordinator, then the label and the explanation say so and the colors are neutral.
const neutral = proposalStatusStyle({
	status: 'outcome_unknown',
	actionType: 'defcon_3',
	unverified: false,
	finalIn: null,
})

for (const [status, label] of [
	['enacted', 'Enacted, unverified'],
	['canceled', 'Canceled, unverified'],
	['superseded', 'Superseded, unverified'],
] as const) {
	const claimed = { status, actionType: 'defcon_3', unverified: true, finalIn: null } as const
	assert.deepEqual(proposalStatusStyle(claimed), { ...neutral, label })
}

// The countdown changes only the label.
const enacted = { status: 'enacted', actionType: 'defcon_3', unverified: false } as const
assert.deepEqual(proposalStatusStyle({ ...enacted, finalIn: 1 }), {
	...proposalStatusStyle({ ...enacted, finalIn: null }),
	label: 'Enacted, final in 1 block',
})

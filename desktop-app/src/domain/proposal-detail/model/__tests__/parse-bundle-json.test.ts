import assert from 'node:assert/strict'
import { parseBundleJson } from '../parse-bundle-json'

const CANCEL = { actionHex: 'cafe', seqNo: 12, authority: 'strata_admin' }
const MANUAL_EXPORT = {
	...CANCEL,
	signatures: [],
	status: 'approved',
	broadcastStatus: 'reveal_confirmed',
	commitTxid: 'ab'.repeat(32),
	revealTxid: 'cd'.repeat(32),
}
const DIFFERENT_PROPOSAL = { ok: false, error: 'This bundle belongs to a different proposal.' }

function parseForCancel(bundle: object) {
	return parseBundleJson(JSON.stringify(bundle), [], null, null, CANCEL)
}

const targetUpdate = { ...MANUAL_EXPORT, actionHex: 'abcd', seqNo: 10 }
assert.deepEqual(parseForCancel(targetUpdate), DIFFERENT_PROPOSAL, 'refuse the target update’s send status')

const matchingCancel = parseForCancel({ ...MANUAL_EXPORT, actionId: 'manual-aabbccdd' })
assert.ok(matchingCancel.ok, 'accept the matching cancel with a Manual screen ID')
assert.equal(matchingCancel.broadcastState.namesProposal, true)

const uppercaseCancel = parseForCancel({ ...MANUAL_EXPORT, actionHex: CANCEL.actionHex.toUpperCase() })
assert.ok(uppercaseCancel.ok, 'accept the matching cancel with an uppercase payload')
assert.equal(uppercaseCancel.broadcastState.namesProposal, true)

const olderCancel = { ...MANUAL_EXPORT, seqNo: 11 }
assert.deepEqual(parseForCancel(olderCancel), DIFFERENT_PROPOSAL, 'refuse an older cancel with the same payload')

console.log('parse-bundle-json: all assertions passed')

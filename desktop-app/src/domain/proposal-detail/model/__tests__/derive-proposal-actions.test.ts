import assert from 'node:assert/strict'
import { deriveProposalActions, type ProposalActionInput } from '../derive-proposal-actions.ts'

const SIGNER_A = '02aaaa'
const SIGNER_B = '02bbbb'
const SIGNER_C = '02cccc'

function proposal(overrides: Partial<ProposalActionInput> = {}): ProposalActionInput {
	return {
		chainState: 'open',
		status: 'pending',
		broadcastStatus: 'idle',
		actionType: 'multisig_update',
		isCancelable: true,
		requiredSignatures: 2,
		signatures: [],
		...overrides,
	}
}

// ── REGRESSION: quorum reached but NOT broadcasted ───────────────────────────
// An eligible signer who has not signed yet must still be able to sign while
// the proposal is not broadcasted, even though quorum is already met.
// Before the fix, the Sign affordance was gated on `!hasQuorum`, so canSign
// was false here — this assertion would FAIL against the buggy code.
{
	const actions = deriveProposalActions(
		proposal({
			status: 'pending',
			broadcastStatus: 'idle',
			requiredSignatures: 2,
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }],
		}),
		SIGNER_C,
	)
	assert.equal(actions.hasQuorum, true, 'quorum reached by signature count')
	assert.equal(actions.broadcastStarted, false, 'broadcast has not started')
	assert.equal(actions.canSign, true, 'eligible non-signer can still sign with quorum but no broadcast')
}

// ── REGRESSION: approved (quorum) + idle broadcast still allows signing ──────
{
	const actions = deriveProposalActions(
		proposal({
			status: 'approved',
			broadcastStatus: 'idle',
			requiredSignatures: 2,
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }],
		}),
		SIGNER_C,
	)
	assert.equal(actions.canSign, true, 'approved-but-not-broadcasted still allows an eligible signer to sign')
	assert.equal(actions.canBroadcast, true, 'approved + idle is broadcastable')
}

// ── Pending, eligible non-signer: can sign ───────────────────────────────────
{
	const actions = deriveProposalActions(proposal({ signatures: [{ signerPubkey: SIGNER_A }] }), SIGNER_B)
	assert.equal(actions.canSign, true, 'pending proposal allows eligible non-signer to sign')
	assert.equal(actions.hasQuorum, false, 'one of two signatures is not quorum')
}

// ── Already signed: cannot sign again ────────────────────────────────────────
{
	const actions = deriveProposalActions(proposal({ signatures: [{ signerPubkey: SIGNER_A }] }), SIGNER_A)
	assert.equal(actions.alreadySigned, true, 'signer present in signatures is alreadySigned')
	assert.equal(actions.canSign, false, 'a signer who already signed cannot sign again')
}

// ── alreadySigned is case-insensitive on pubkey ──────────────────────────────
{
	const actions = deriveProposalActions(proposal({ signatures: [{ signerPubkey: SIGNER_A.toUpperCase() }] }), SIGNER_A)
	assert.equal(actions.alreadySigned, true, 'pubkey match is case-insensitive')
}

// ── Broadcast started: signing is closed ─────────────────────────────────────
{
	const actions = deriveProposalActions(
		proposal({
			status: 'approved',
			broadcastStatus: 'commit_broadcasted',
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }],
		}),
		SIGNER_C,
	)
	assert.equal(actions.broadcastStarted, true, 'commit_broadcasted means broadcast started')
	assert.equal(actions.canSign, false, 'once broadcast starts, signing is no longer offered')
	assert.equal(actions.canBroadcast, false, 'cannot re-broadcast while the claim is live')
}

// A stale empty claim never published a transaction. Send comes back; signing stays closed.
{
	const actions = deriveProposalActions(
		proposal({
			status: 'approved',
			broadcastStatus: 'commit_broadcasted',
			broadcastClaimStale: true,
			requiredSignatures: 2,
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }],
		}),
		SIGNER_C,
	)
	assert.equal(actions.canBroadcast, true, 'a stale empty claim can be sent again')
	assert.equal(actions.canSign, false, 'the claim already closed signing')
}

// ── reveal_confirmed (the screenshot case): no signing ───────────────────────
{
	const actions = deriveProposalActions(
		proposal({
			status: 'approved',
			broadcastStatus: 'reveal_confirmed',
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }],
		}),
		SIGNER_C,
	)
	assert.equal(actions.canSign, false, 'reveal-confirmed proposal does not offer signing')
}

// ── Terminal states: no actions ──────────────────────────────────────────────
for (const status of ['enacted', 'canceled', 'expired'] as const) {
	const actions = deriveProposalActions(
		proposal({ status, signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_B }] }),
		SIGNER_C,
	)
	assert.equal(actions.isTerminal, true, `${status} is terminal`)
	assert.equal(actions.canSign, false, `${status}: no signing`)
	assert.equal(actions.canBroadcast, false, `${status}: no broadcast`)
}

// ── No connected signer: cannot sign ─────────────────────────────────────────
{
	const actions = deriveProposalActions(proposal(), null)
	assert.equal(actions.canSign, false, 'no signerPubkey means no sign affordance')
	assert.equal(actions.alreadySigned, false, 'no signer cannot have already signed')
}

// ── Cancelability: a queued update whose action has a cancel window ──────────
// The field is the backend's answer about the action (its live confirmation depth), never the
// authority's. The on-chain terms are the other half: a cancel names the update's id in the ASM
// queue, so until the reveal confirms there is nothing to cancel — offering it earlier sends the
// signer to a sign step that can only fail.
{
	const queued = { chainState: 'queued', status: 'approved', broadcastStatus: 'reveal_confirmed' } as const

	const actions = deriveProposalActions(proposal({ ...queued, actionType: 'defcon_3', isCancelable: true }), SIGNER_A)
	assert.equal(actions.canCancel, true, 'defcon_3 cancel follows the backend field, not authority')

	const defcon1 = deriveProposalActions(
		proposal({ ...queued, chainState: 'sequence_number_used', actionType: 'defcon_1', isCancelable: false }),
		SIGNER_A,
	)
	assert.equal(defcon1.canCancel, false, 'defcon_1 with depth 0 offers no cancel')

	for (const broadcastStatus of ['idle', 'commit_broadcasted', 'reveal_broadcasted', 'failed'] as const) {
		const notQueued = deriveProposalActions(
			proposal({ status: 'approved', broadcastStatus, actionType: 'defcon_3', isCancelable: true }),
			SIGNER_A,
		)
		assert.equal(notQueued.canCancel, false, `an approved update not yet queued (${broadcastStatus}) offers no cancel`)
	}

	const pending = deriveProposalActions(
		proposal({ status: 'pending', broadcastStatus: 'reveal_confirmed', isCancelable: true }),
		SIGNER_A,
	)
	assert.equal(pending.canCancel, false, 'only an approved update can be cancelled')
}

console.log('derive-proposal-actions: all assertions passed.')

for (const chainState of ['unknown', 'sequence_number_used', 'target_not_queued', 'stale_signatures'] as const) {
	const actions = deriveProposalActions(proposal({ status: 'approved', chainState }), SIGNER_A)
	assert.deepEqual([actions.canSign, actions.canBroadcast, actions.canCancel], [false, false, false])
}

assert.equal(deriveProposalActions(proposal({ chainState: 'queued' }), SIGNER_A).canCancel, true)
assert.equal(
	deriveProposalActions(proposal({ chainState: 'too_early', status: 'approved' }), SIGNER_A).canBroadcast,
	false,
)
assert.equal(deriveProposalActions(proposal({ provisionalStatus: 'superseded' }), SIGNER_A).canSign, false)

assert.equal(
	deriveProposalActions(
		proposal({
			chainState: 'open',
			status: 'approved',
			signatures: [{ signerPubkey: SIGNER_A }, { signerPubkey: SIGNER_A }],
		}),
		SIGNER_B,
	).canBroadcast,
	false,
	'approval from queue evidence cannot substitute for missing signatures after a reorg',
)

import { allowsSigning, type AsmProposalState } from '@/lib/asm-proposal-state'
import type { ActionType, BroadcastStatus, ProposalStatus } from '@/api/proposals'
import { isAbandonedCommitClaim } from '@/lib/proposal-send-state'
import { hasProposalQuorum, isTerminalProposalStatus } from '@/lib/proposal-status'

// Minimal proposal shape needed to derive which signer actions are available.
// Kept as a structural subset of `Proposal` so callers pass the real domain
// object while tests can build lean fixtures.
export type ProposalActionInput = {
	chainState?: AsmProposalState
	provisionalStatus?: string
	status: ProposalStatus
	broadcastStatus: BroadcastStatus
	broadcastClaimStale?: boolean
	actionType: ActionType
	isCancelable: boolean
	requiredSignatures: number
	signatures: ReadonlyArray<{ signerPubkey: string }>
}

export type ProposalActions = {
	isTerminal: boolean
	hasQuorum: boolean
	broadcastStarted: boolean
	alreadySigned: boolean
	canSign: boolean
	canBroadcast: boolean
	canCancel: boolean
}

type CancelableInput = {
	chainState?: AsmProposalState
	provisionalStatus?: string
	cancelProposal?: { actionId: string } | null
	status: ProposalStatus
	broadcastStatus: BroadcastStatus
	isCancelable: boolean
}

export function canCancelProposal(proposal: CancelableInput): boolean {
	// If a used update is queued, then only cancel actions are offered.
	return (
		proposal.chainState === 'queued' &&
		!proposal.provisionalStatus &&
		!isTerminalProposalStatus(proposal.status) &&
		proposal.cancelProposal == null
	)
}

// Single source of truth for signer-facing action availability on a proposal.
//
// Key rule: signing is gated on the broadcast NOT having started — never on
// quorum. A proposal that has reached quorum but is not yet broadcasted
// (`broadcastStatus === 'idle'`) must still allow an eligible, not-yet-signed
// signer to add their signature.
export function deriveProposalActions(proposal: ProposalActionInput, signerPubkey: string | null): ProposalActions {
	const isTerminal = isTerminalProposalStatus(proposal.status)
	const hasQuorum = hasProposalQuorum(proposal)
	const broadcastStarted = proposal.broadcastStatus !== 'idle'

	const alreadySigned =
		signerPubkey !== null &&
		proposal.signatures.some((s) => s.signerPubkey.toLowerCase() === signerPubkey.toLowerCase())

	const canSign =
		!proposal.provisionalStatus &&
		allowsSigning(proposal.chainState ?? 'unknown') &&
		!isTerminal &&
		!broadcastStarted &&
		signerPubkey !== null &&
		!alreadySigned

	// `failed` re-opens sending on purpose. The backend accepts a re-broadcast from
	// `Idle | Failed` and rejects every other state with a conflict, so hiding the
	// button after a failure would strand the user in a state the API can recover
	// from (#432). An empty `commit_broadcasted` claim past the reclaim window is the
	// same hole: the app died before any txid was stored, and the backend takes that
	// row again. Inside the window the claimer may still be signing, so no button.
	const canBroadcast =
		!proposal.provisionalStatus &&
		proposal.chainState === 'open' &&
		hasQuorum &&
		proposal.status === 'approved' &&
		(proposal.broadcastStatus === 'idle' ||
			proposal.broadcastStatus === 'failed' ||
			isAbandonedCommitClaim(proposal.broadcastStatus, proposal.broadcastClaimStale))

	return {
		isTerminal,
		hasQuorum,
		broadcastStarted,
		alreadySigned,
		canSign,
		canBroadcast,
		canCancel: canCancelProposal(proposal),
	}
}

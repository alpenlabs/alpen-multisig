import type { AsmActionType as ActionType, AsmStatus as ProposalStatus } from '@/types/asm-admin'
export type HarborActivationCandidate = {
	bundleId: string
	actionType: ActionType
	status: ProposalStatus
	unverified: boolean
	activationHeight: number | null
	seqNo: string
}

/** Both levers set the same flag; only the delay differs. */
const HARBOR_ACTIVATING_ACTIONS: readonly ActionType[] = ['defcon_1', 'defcon_3']

// This note has no "unverified" mark, so leave out every outcome from the coordinator.
// Compare only observed heights. Break a tie by the full decimal sequence number.
export function changedNothingActionIds(proposals: readonly HarborActivationCandidate[]): ReadonlySet<string> {
	const activations = proposals
		.filter(
			(proposal): proposal is HarborActivationCandidate & { activationHeight: number } =>
				HARBOR_ACTIVATING_ACTIONS.includes(proposal.actionType) &&
				proposal.status === 'enacted' &&
				!proposal.unverified &&
				proposal.activationHeight !== null,
		)
		.sort(
			(first, second) =>
				first.activationHeight - second.activationHeight ||
				(BigInt(first.seqNo) < BigInt(second.seqNo) ? -1 : BigInt(second.seqNo) < BigInt(first.seqNo) ? 1 : 0),
		)
	return new Set(activations.slice(1).map((proposal) => proposal.bundleId))
}

/**
 * Whether a superseded proposal is one the harbor swallowed rather than one that lost a race.
 *
 * The two are indistinguishable in the proposal's own record — both end with the sequence number
 * consumed and the action gone from the queue — so the answer needs the bridge's live state, which
 * is why it takes the flag rather than reading it. Live is sound: activation is a `set_activated(true)`
 * on a flag with no reset and no de-escalating action upstream, so a harbor that is up now was up
 * when the rotation was mined, or came up after it.
 *
 * That "or came up after it" is the residual ambiguity: a rotation genuinely superseded by a rival
 * action, with the harbor raised afterwards, reads as swallowed. The attribution is then wrong and
 * the advice still right — a replacement really would be discarded — a trade accepted on purpose.
 *
 * An outcome from the coordinator is no basis for this answer.
 *
 * The action type is load-bearing and not a formality: every other action is applied whatever the
 * harbor is doing, and a superseded Defcon really did lose its sequence number to something else.
 */
export function harborFrozeDestination(
	proposal: { actionType: ActionType; status: ProposalStatus; unverified: boolean },
	harborActivated: boolean,
): boolean {
	return (
		harborActivated &&
		!proposal.unverified &&
		proposal.status === 'superseded' &&
		proposal.actionType === 'safe_harbor_address_update'
	)
}

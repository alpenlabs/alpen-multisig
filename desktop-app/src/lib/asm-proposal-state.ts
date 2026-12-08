export const stateLabels = {
	open: 'Open',
	too_early: 'Too early',
	stale_signatures: 'The signer set or threshold changed. Create a new proposal.',
	queued: 'Awaiting enactment',
	sequence_number_used: 'Sequence number used',
	target_not_queued: 'This update is no longer in the queue. Nothing to cancel.',
	unknown: 'The ASM could not answer.',
}

export type AsmProposalState = keyof typeof stateLabels

export type CollectedSigners = { signerKeys: string[]; requiredSignatures?: number }

export function allowsSigning(state: AsmProposalState) {
	return state === 'open' || state === 'too_early'
}

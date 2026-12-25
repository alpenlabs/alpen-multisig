import type { AsmBundle } from '@/types/asm-admin'
import { isTerminalProposalStatus } from '@/lib/proposal-status'

export function deriveProposalActions(
	proposal: Pick<AsmBundle, 'status' | 'signedBy' | 'isCancelable' | 'target' | 'canSend'>,
	signerPubkey: string | null,
) {
	const { status, signedBy, isCancelable, target } = proposal
	const alreadySigned =
		signerPubkey !== null && signedBy.some((key) => key.toLowerCase() === signerPubkey.toLowerCase())
	const actionable = target === null || target.queued
	return {
		isTerminal: isTerminalProposalStatus(status),
		hasQuorum: status === 'approved' || status === 'awaiting_enactment',
		alreadySigned,
		canSign: actionable && signerPubkey !== null && !alreadySigned && (status === 'pending' || status === 'approved'),
		canBroadcast: proposal.canSend,
		canCancel: isCancelable,
	}
}

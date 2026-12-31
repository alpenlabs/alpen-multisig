import { useLocation, useParams } from 'react-router-dom'
import { useAsm } from '@/hooks/use-asm'
import { showsActivationCountdown } from '@/lib/proposal-status'
import type { CancelTarget } from '@/types/asm-admin'

export function useCancelTarget() {
	const { actionId } = useParams()
	const { overview, proposals } = useAsm()
	const { state } = useLocation() as { state: CancelTarget | null }
	const selected = proposals.find((bundle) => bundle.bundleId === actionId)
	const cancel = selected?.target ? selected : null
	const target = cancel?.target ?? (actionId === 'queued' ? state : null)
	// Someone can share the proposal of an unknown update while its cancel screen is open.
	const shared = proposals.find(
		(bundle) =>
			bundle.status === 'awaiting_enactment' &&
			bundle.updateIdInQueue === target?.updateId &&
			bundle.actionHex === target.actionHex,
	)
	const proposal = cancel ? cancel.targetProposal : (selected ?? shared ?? null)
	const unknown = overview?.unknownUpdates.find(
		(update) => update.updateId === target?.updateId && update.actionHex === target.actionHex,
	)
	const update = proposal ?? unknown
	const activation =
		proposal && showsActivationCountdown(proposal) ? proposal.activationHeight : unknown?.activationHeight

	return {
		actionId,
		cancel,
		proposal,
		update,
		updateId: proposal?.updateIdInQueue ?? unknown?.updateId,
		activation,
		embedded: unknown ?? cancel?.target,
		state,
	}
}

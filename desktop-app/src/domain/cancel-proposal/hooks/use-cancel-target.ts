import { useLocation, useParams } from 'react-router-dom'
import { useAsm } from '@/hooks/use-asm'
import type { CancelTarget } from '@/types/asm-admin'

export function useCancelTarget() {
	const { actionId } = useParams()
	const { overview, proposals } = useAsm()
	const { state } = useLocation() as { state: CancelTarget | null }
	const selected = proposals.find((bundle) => bundle.bundleId === actionId)
	const cancel = selected?.target ? selected : null
	const proposal = cancel ? cancel.targetProposal : (selected ?? null)
	const target = cancel?.target ?? (actionId === 'queued' ? state : null)
	const unknown = overview?.unknownUpdates.find(
		(update) => update.updateId === target?.updateId && update.actionHex === target.actionHex,
	)
	const update = proposal ?? unknown

	return { actionId, cancel, proposal, unknown, update, embedded: unknown ?? cancel?.target, state }
}

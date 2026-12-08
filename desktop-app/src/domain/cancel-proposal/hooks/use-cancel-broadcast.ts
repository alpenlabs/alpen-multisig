import { useBroadcastProposal } from '@/domain/broadcast-proposal/hooks/use-broadcast-proposal'
import type { SignerKind } from '@/domain/broadcast-proposal/hooks/use-broadcast-proposal'
import { useProposalDetail } from '@/domain/proposal-detail/hooks/use-proposal-detail'
import type { BroadcastError, BroadcastPhase } from '@/domain/broadcast-proposal/model/broadcast-proposal'
import { deriveBroadcastError } from '@/domain/broadcast-proposal/model/broadcast-proposal'
import { type BroadcastResult, type PrepareBroadcastResult, type Proposal } from '@/api/proposals'
import type { WalletAdapter } from '@/wallet/types'

type UseCancelBroadcastReturn = {
	isResolvingCancel: boolean
	cancelResolveError: BroadcastError | null
	cancelActionId: string | null
	targetQueued: boolean | null
	targetQueuedError: string | null
	phase: BroadcastPhase
	bundle: PrepareBroadcastResult | null
	result: BroadcastResult | null
	proposal: Proposal | null
	error: BroadcastError | null
	canResubmit: boolean
	prepare: () => Promise<void>
	broadcast: () => Promise<void>
}

export function useCancelBroadcast(
	baseUrl: string,
	targetActionId: string,
	/** `null` while fee presets load — broadcast stays blocked until ready. */
	feeRateSatPerKvb: number | null,
	/** Drives the `awaiting-device` phase — a hardware signer must be prompted before the commit. */
	signerKind: SignerKind = 'mnemonic',
	/** Required to (re)bind the Admin Wallet session and check the hardware binding before sending. */
	adapter?: WalletAdapter,
): UseCancelBroadcastReturn {
	const { proposal: targetProposal, isLoading, error: targetError } = useProposalDetail(baseUrl, targetActionId)

	const cancelActionId = targetProposal?.cancelProposal?.actionId ?? null

	const broadcastState = useBroadcastProposal(baseUrl, cancelActionId ?? '', feeRateSatPerKvb, signerKind, adapter)

	const state = broadcastState.proposal?.chainState
	const targetQueued = state === 'target_not_queued' ? false : state === 'open' ? true : null
	const targetQueuedError = state === 'unknown' ? 'The ASM could not answer.' : null

	return {
		isResolvingCancel: isLoading,
		cancelResolveError: targetError != null ? deriveBroadcastError(targetError) : null,
		cancelActionId,
		targetQueued,
		targetQueuedError,
		...broadcastState,
	}
}

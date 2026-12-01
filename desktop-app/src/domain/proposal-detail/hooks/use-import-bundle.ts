import { useState } from 'react'
import { getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { approveProposal, reportBroadcastProgress, type Proposal } from '@/api/proposals'
import type { ImportBroadcastState } from '@/domain/proposal-detail/components/import-bundle-modal'
import type { PastedSignature } from '@/domain/proposal-detail/model/pasted-signature'
import { IMPORTED_PAIR_IGNORED_NOTICE, importedPairIgnored } from '@/domain/proposal-detail/model/imported-pair'

export function useImportBundle(proposal: Proposal | null, onImported: () => void) {
	const [importNotice, setImportNotice] = useState<string | null>(null)

	async function handlePasteSignatures(signatures: PastedSignature[], broadcastState: ImportBroadcastState) {
		if (!proposal) return

		const { actionId } = proposal
		setImportNotice(null)
		const notices: string[] = []
		for (const signature of signatures) {
			const result = await approveProposal({ baseUrl: getOrchestratorBaseUrl(), actionId, ...signature })

			if (!result.ok) {
				notices.push(`Failed to import signature for ${signature.signerPubkey}: ${result.error}`)
			}
		}
		const hasNewBroadcastData =
			broadcastState.broadcastStatus !== null ||
			broadcastState.commitTxid !== null ||
			broadcastState.revealTxid !== null

		if (hasNewBroadcastData) {
			const effectiveBroadcastStatus = broadcastState.broadcastStatus ?? proposal.broadcastStatus
			// Sync broadcast state without proposalStatus so this call always succeeds.
			const synced = await reportBroadcastProgress({
				baseUrl: getOrchestratorBaseUrl(),
				actionId,
				broadcastStatus: effectiveBroadcastStatus,
				commitTxid: broadcastState.commitTxid ?? undefined,
				revealTxid: broadcastState.revealTxid ?? undefined,
			})

			// A pair the row does not track is ignored with a 200 (#605): say so rather than let the
			// import look applied.
			if (synced.ok && importedPairIgnored(broadcastState.revealTxid, synced.data.revealTxid)) {
				notices.push(IMPORTED_PAIR_IGNORED_NOTICE)
			}

			// If reveal is confirmed, attempt enacted transition in a separate call.
			// Backend validates against ASM — 409 means not yet confirmed; non-fatal,
			// reload reconcile will transition when ASM confirms.
			// Never for a cancel: a direct Enacted write skips the reconcile that also marks the
			// target Canceled, so the cancel is left for the reconcile, as the cancel broadcast does.
			if (effectiveBroadcastStatus === 'reveal_confirmed' && proposal.kind !== 'cancel') {
				await reportBroadcastProgress({
					baseUrl: getOrchestratorBaseUrl(),
					actionId,
					broadcastStatus: 'reveal_confirmed',
					proposalStatus: 'enacted',
					// Name the imported reveal. A report with no reveal does not move a row that
					// already tracks a pair, so this cannot enact a different one (#605).
					commitTxid: broadcastState.commitTxid ?? undefined,
					revealTxid: broadcastState.revealTxid ?? undefined,
				})
			}
		}

		setImportNotice(notices.join('\n') || null)
		onImported()
	}

	return { importNotice, handlePasteSignatures }
}

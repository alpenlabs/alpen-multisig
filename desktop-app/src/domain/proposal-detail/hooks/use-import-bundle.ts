import { useState } from 'react'
import { getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { approveProposal, reportBroadcastProgress, resolveBroadcastStatus, type Proposal } from '@/api/proposals'
import type { ImportBroadcastState } from '@/domain/proposal-detail/components/import-bundle-modal'
import type { PastedSignature } from '@/domain/proposal-detail/model/pasted-signature'
import { IMPORTED_PAIR_IGNORED_NOTICE, importedPairIgnored } from '@/domain/proposal-detail/model/imported-pair'

function skippedSendingStatusNotice(reason: string): string {
	return (
		`The signatures were imported. The bundle's sending status was not applied, because ${reason}. ` +
		'If this page shows that someone is sending this proposal, wait. Otherwise you can press Send. ' +
		'If an earlier send of this proposal is mined first, yours is rejected and only its fees are lost.'
	)
}

async function importSendingStatus(proposal: Proposal, state: ImportBroadcastState): Promise<string | null> {
	const { actionId } = proposal
	const { broadcastStatus, commitTxid, revealTxid } = state

	if (broadcastStatus === null) return null

	if (!state.namesProposal) return skippedSendingStatusNotice('the bundle does not name its proposal')

	if (!commitTxid || !revealTxid) return skippedSendingStatusNotice('the bundle does not name its transactions')

	const resolved = await resolveBroadcastStatus({ commitTxid, revealTxid, checkElectrum: true })

	if (
		!resolved.ok ||
		(resolved.data.broadcastStatus !== 'reveal_confirmed' && !resolved.data.electrumRevealConfirmed)
	) {
		return skippedSendingStatusNotice('its transactions are not mined yet')
	}

	const synced = await reportBroadcastProgress({
		baseUrl: getOrchestratorBaseUrl(),
		actionId,
		broadcastStatus: 'reveal_confirmed',
		commitTxid,
		revealTxid,
	})

	if (!synced.ok) return synced.error

	if (importedPairIgnored(revealTxid, synced.data.revealTxid)) return IMPORTED_PAIR_IGNORED_NOTICE

	if (synced.data.broadcastStatus === 'reveal_broadcasted') {
		return (
			"The signatures were imported. The bundle's reveal is mined. " +
			'The orchestrator records it as confirmed once its own Bitcoin node sees the block.'
		)
	}

	// The ASM validates enactment. Cancel reconciliation also updates the target proposal.
	if (synced.data.broadcastStatus === 'reveal_confirmed' && proposal.kind !== 'cancel') {
		await reportBroadcastProgress({
			baseUrl: getOrchestratorBaseUrl(),
			actionId,
			broadcastStatus: 'reveal_confirmed',
			proposalStatus: 'enacted',
			commitTxid,
			revealTxid,
		})
	}

	return null
}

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

		const sendingNotice = await importSendingStatus(proposal, broadcastState)

		if (sendingNotice) notices.push(sendingNotice)

		setImportNotice(notices.join('\n') || null)
		onImported()
	}

	return { importNotice, handlePasteSignatures }
}

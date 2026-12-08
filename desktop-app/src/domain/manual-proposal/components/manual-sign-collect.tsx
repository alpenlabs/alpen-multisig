import type { AsmProposalState } from '@/lib/asm-proposal-state'
import type { DeviceSigningDisplay } from '@/lib/device-signing-display'
import { ProposalDetail } from '@/domain/proposal-detail/components/proposal-detail'
import type { DecodedProposalData } from '@/domain/proposal-detail/hooks/use-decoded-proposal'
import type { ManualImportData, ManualSignature } from '@/domain/manual-proposal/model/manual-proposal.types'
import { buildManualBundle, buildSyntheticProposal } from '@/domain/manual-proposal/model/synthetic-proposal'
import type { ImportBroadcastState } from '@/domain/proposal-detail/components/import-bundle-modal'
import type { PastedSignature } from '@/domain/proposal-detail/model/pasted-signature'

type Props = {
	chainState: AsmProposalState
	importData: ManualImportData
	decodedData: DecodedProposalData
	/** What the connected device shows for this action — nothing for software signers. */
	deviceDisplay: DeviceSigningDisplay
	signBlockedReason: string | null
	localSignatures: ManualSignature[]
	requiredSignatures: number | null
	hasQuorum: boolean
	isSigning: boolean
	signError: string | null
	signerPubkey: string | null
	onSign: () => void
	onBroadcast: () => void
	onPasteSignatures?: (sigs: PastedSignature[], broadcastState: ImportBroadcastState) => void
}

export function ManualSignCollect({
	importData,
	decodedData,
	chainState,
	deviceDisplay,
	signBlockedReason,
	localSignatures,
	requiredSignatures,
	hasQuorum,
	isSigning,
	signError,
	signerPubkey,
	onSign,
	onBroadcast,
	onPasteSignatures,
}: Props) {
	const syntheticProposal = buildSyntheticProposal({ importData, localSignatures, requiredSignatures, hasQuorum })

	return (
		<div className="space-y-4">
			{isSigning && (
				<div className="rounded-xl border border-[#bfdbfe] bg-[#eff6ff] px-4 py-3">
					<p className="m-0 text-body-sm text-[#1d4ed8]">Waiting for hardware wallet approval…</p>
				</div>
			)}

			{signError && (
				<div className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
					<p className="m-0 text-body-sm font-medium text-danger">Signing failed</p>
					<p className="m-0 mt-0.5 text-label text-danger-deep">{signError}</p>
				</div>
			)}

			<ProposalDetail
				chainState={chainState}
				proposal={
					chainState === 'unknown' && importData.status
						? {
								...syntheticProposal,
								status: importData.status,
								broadcastStatus: importData.broadcastStatus ?? syntheticProposal.broadcastStatus,
							}
						: syntheticProposal
				}
				bundle={{
					...buildManualBundle({
						...syntheticProposal,
						requiredSignatures: importData.requiredSignatures ?? requiredSignatures ?? 0,
					}),
					...(importData.status ? { status: importData.status } : {}),
					...(importData.broadcastStatus ? { broadcastStatus: importData.broadcastStatus } : {}),
					...(importData.hasCancel ? { hasCancel: true } : {}),
				}}
				checkBundleProposal
				signerPubkey={signerPubkey}
				decodedData={decodedData}
				deviceDisplay={deviceDisplay}
				signBlockedReason={signBlockedReason}
				onSign={isSigning ? () => {} : onSign}
				onBroadcast={onBroadcast}
				onPasteSignatures={onPasteSignatures}
			/>
		</div>
	)
}

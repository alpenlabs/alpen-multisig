import { useState } from 'react'
import type { Proposal } from '@/api/proposals'
import { saveJsonFile, writeClipboard } from '@/api/tauri-bridge'
import { CopyClipboardIcon, DownloadIcon, ImportJsonIcon } from '@/assets/icons'
import { ImportBundleModal, type ImportBroadcastState } from './import-bundle-modal'
import type { PastedSignature } from '../model/pasted-signature'
import { isTerminalProposalStatus } from '@/lib/proposal-status'

export type ProposalBundle = Pick<Proposal, 'actionHex' | 'seqNo' | 'authority' | 'status' | 'signatures'>

type Props = {
	proposal: Proposal
	bundle?: ProposalBundle
	onPasteSignatures?: (signatures: PastedSignature[], broadcastState: ImportBroadcastState) => void
	/** Require object bundles to identify the displayed proposal. */
	checkBundleProposal?: boolean
}

export function ProposalBundleActions({
	proposal,
	bundle = proposal,
	onPasteSignatures,
	checkBundleProposal = false,
}: Props) {
	const [bundleCopied, setBundleCopied] = useState(false)
	const [bundleDownloaded, setBundleDownloaded] = useState(false)
	const [showImportModal, setShowImportModal] = useState(false)
	const isTerminal = isTerminalProposalStatus(proposal.status)

	function handleCopyBundle() {
		void writeClipboard(JSON.stringify(bundle, null, 2)).then(() => {
			setBundleCopied(true)
			setTimeout(() => setBundleCopied(false), 2000)
		})
	}

	function handleDownloadBundle() {
		void saveJsonFile(JSON.stringify(bundle, null, 2), `proposal-${proposal.seqNo}.json`).then(() => {
			setBundleDownloaded(true)
			setTimeout(() => setBundleDownloaded(false), 2000)
		})
	}

	return (
		<>
			<div className="flex shrink-0 items-center gap-1.5">
				{!isTerminal && onPasteSignatures && (
					<div className="group relative">
						<button
							type="button"
							aria-label="Import bundle"
							onClick={() => setShowImportModal(true)}
							className="inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]"
						>
							<ImportJsonIcon width={12} height={12} className="text-current" />
						</button>
						<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
							Import bundle
						</span>
					</div>
				)}
				<div className="group relative">
					<button
						type="button"
						aria-label="Copy bundle"
						onClick={handleCopyBundle}
						className="inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]"
					>
						{bundleCopied ? (
							<span className="text-[#0f9d7a]">Copied!</span>
						) : (
							<CopyClipboardIcon width={12} height={12} className="text-current" />
						)}
					</button>
					{!bundleCopied && (
						<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
							Copy bundle
						</span>
					)}
				</div>
				<div className="group relative">
					<button
						type="button"
						aria-label="Download bundle"
						onClick={handleDownloadBundle}
						className="inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]"
					>
						{bundleDownloaded ? (
							<span className="text-[#0f9d7a]">Saved!</span>
						) : (
							<DownloadIcon width={12} height={12} className="text-current" />
						)}
					</button>
					{!bundleDownloaded && (
						<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
							Download bundle
						</span>
					)}
				</div>
			</div>
			{showImportModal && onPasteSignatures && (
				<ImportBundleModal
					existingSignatures={proposal.signatures}
					existingCommitTxid={proposal.commitTxid ?? null}
					existingRevealTxid={proposal.revealTxid ?? null}
					onImport={onPasteSignatures}
					onClose={() => setShowImportModal(false)}
					expectedProposal={
						checkBundleProposal
							? { actionHex: proposal.actionHex, seqNo: proposal.seqNo, authority: proposal.authority }
							: undefined
					}
				/>
			)}
		</>
	)
}

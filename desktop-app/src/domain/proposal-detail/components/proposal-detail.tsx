import { SendResultCard } from '@/domain/broadcast-proposal/components/send-result-card'
import { HexCopyRow } from '@/domain/broadcast-proposal/components/hex-copy-row'
import { ProposalBundleActions } from '@/domain/proposal-detail/components/proposal-bundle-actions'
import type { Proposal } from '@/hooks/use-asm'
import { CheckCircleEmeraldIcon, SendIcon } from '@/assets/icons'
import { ApprovalsList } from '@/components/approvals-list'
import { SignerSetChangeTable } from '@/domain/signer-set-change/components/signer-set-change-table'
import { sweepDestinationSection } from '../model/sweep-destination-section'
import { Destination, SafeHarborChangeTable } from '@/domain/safe-harbor-change/components/safe-harbor-change-table'
import type { DecodedProposalData } from '@/domain/proposal-detail/hooks/use-decoded-proposal'

import { deriveProposalActions } from '@/domain/proposal-detail/model/derive-proposal-actions'
import { authorityDisplayName } from '@/lib/authority-label'
import { inferProposalTypeLabel } from '@/lib/proposal-type-label'
import {
	PROPOSAL_STATUS_STYLE,
	proposalDisplayStatus,
	outcomeExplanation,
	type DisplayStatus,
} from '@/lib/proposal-status'

type Props = {
	proposal: Proposal
	signerPubkey: string | null
	decodedData: DecodedProposalData
	onSign: () => void
	onBroadcast: () => void
}

function SectionLabel({ children }: { children: string }) {
	return <p className="mb-2 text-mono-sm font-semibold uppercase tracking-wider text-[#9ca3af]">{children}</p>
}

function StatusBadge({ status }: { status: DisplayStatus }) {
	const s = PROPOSAL_STATUS_STYLE[status]
	return (
		<span
			className="inline-flex shrink-0 items-center gap-1.5 rounded-md border px-2.5 py-0.75 text-mono-sm font-medium whitespace-nowrap"
			style={{ background: s.bg, color: s.text, borderColor: s.border }}
		>
			<span className="h-1.5 w-1.5 flex-none rounded-full" style={{ background: s.dot }} aria-hidden="true" />
			{s.label}
		</span>
	)
}

export function ProposalDetail({ proposal, signerPubkey, decodedData, onSign, onBroadcast }: Props) {
	const collectedSignatures = proposal.signedBy.length
	const requiredSignatures = proposal.threshold
	const signaturesProgress =
		requiredSignatures === 0 ? 100 : Math.min((collectedSignatures / requiredSignatures) * 100, 100)

	const { isTerminal, hasQuorum, alreadySigned, canSign, canBroadcast } = deriveProposalActions(proposal, signerPubkey)
	const explanation = outcomeExplanation(proposal, decodedData.safeHarborActivated)
	const displayStatus = proposalDisplayStatus(proposal)

	const destinationSection = sweepDestinationSection(decodedData)
	const title = proposal.title

	return (
		<div className="space-y-4">
			{/* ── Header card ── */}
			<div className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm">
				<div className="p-6 pb-5">
					<div className="flex items-start justify-between gap-3">
						<div className="min-w-0 flex-1">
							<h2 className="m-0 font-display text-display-md leading-[1.2] text-[#0a0a0a]">{title}</h2>
							<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
								#{proposal.seqNo} · {authorityDisplayName(proposal.authority)} · {inferProposalTypeLabel(proposal)}
							</p>
						</div>
						<StatusBadge status={displayStatus} />
					</div>

					{/* Signatures progress */}
					<div className="mt-5">
						<div className="mb-1.5 flex items-center justify-between gap-3">
							<p className="m-0 text-body-sm font-medium text-[#121212]">Signatures</p>
							<p className="m-0 text-body-sm font-medium text-[#121212]">
								{collectedSignatures} / {requiredSignatures} <span className="font-normal text-[#6b7280]">signed</span>
							</p>
						</div>
						<div className="h-1.5 rounded-full bg-[#ebedf0]">
							<div
								className="h-1.5 rounded-full transition-all"
								style={{
									width: `${signaturesProgress}%`,
									background: hasQuorum || isTerminal ? '#0f9d7a' : '#111827',
								}}
							/>
						</div>
					</div>

					{canBroadcast && (
						<p className="m-0 mt-3 inline-flex items-center gap-1.5 text-body-sm font-medium text-[#0f9d7a]">
							<CheckCircleEmeraldIcon width={14} height={14} className="block shrink-0" />
							Quorum reached — ready to send
						</p>
					)}
				</div>
			</div>

			{/* ── Sweep destination change ──
			    The detail screen is where every approver after the author decides: they never saw the
			    create form, so without this section they are asked to authorize where the bridge sweeps
			    to from a screen that does not name it. */}
			{destinationSection !== null && (
				<div className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm">
					<div className="border-b border-[#f3f4f6] px-6 py-4">
						<SectionLabel>Sweep destination</SectionLabel>
					</div>
					{destinationSection.kind === 'change' ? (
						<SafeHarborChangeTable change={destinationSection.change} />
					) : (
						<div className="px-4 py-3">
							<p className="m-0 mb-1.5 text-mono-sm font-semibold uppercase tracking-wider text-[#9ca3af]">Proposed</p>
							<Destination destination={destinationSection.proposed} />
						</div>
					)}
				</div>
			)}

			{/* ── Signer set change ── */}
			{decodedData.signerSetChange !== null && (
				<div className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm">
					<div className="border-b border-[#f3f4f6] px-6 py-4">
						<SectionLabel>Signer set change</SectionLabel>
					</div>
					<SignerSetChangeTable change={decodedData.signerSetChange} />
				</div>
			)}

			{/* ── Approvals ── */}
			<ApprovalsList
				signatures={proposal.signedBy}
				allSigners={decodedData.allSigners}
				signerPubkey={signerPubkey}
				requiredSignatures={requiredSignatures}
				isPending={displayStatus === 'pending' && !hasQuorum}
			/>

			<OwnSends pairs={proposal.ownSends} />
			{/* ── Action buttons ── */}
			<div className="flex items-center justify-between gap-3">
				<div className="flex-1 space-y-2">
					{canBroadcast && (
						<button
							type="button"
							data-testid="e2e-detail-broadcast-button"
							className="inline-flex w-full items-center justify-center gap-1.5 rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black"
							onClick={onBroadcast}
						>
							<SendIcon width={14} height={14} />
							Send
						</button>
					)}

					{explanation && <p className="text-body-sm text-[#6b7280]">{explanation}</p>}
					{canSign && (
						<button
							type="button"
							data-testid="e2e-detail-sign-button"
							className="w-full rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black disabled:opacity-50"
							onClick={onSign}
						>
							Sign
						</button>
					)}

					{!isTerminal && !hasQuorum && alreadySigned && (
						<div className="rounded-xl border border-[#d1fae5] bg-[#f0fdf4] px-4 py-3">
							<p className="m-0 text-body-sm font-medium text-[#065f46]">
								You have signed this proposal. Waiting for other signers to reach quorum.
							</p>
						</div>
					)}
				</div>

				<ProposalBundleActions bundleId={proposal.bundleId} />
			</div>
		</div>
	)
}

export function OwnSends({ pairs }: { pairs: Proposal['ownSends'] }) {
	return (
		<>
			{pairs.map((pair) =>
				pair.failure ? (
					<SendResultCard key={pair.revealTxid} error={pair.failure} />
				) : (
					<div key={pair.revealTxid} className="space-y-3 rounded-xl border border-[#e5e7eb] bg-white p-5 shadow-sm">
						<HexCopyRow label="Commit TXID" value={pair.commitTxid} />
						<HexCopyRow label="Reveal TXID" value={pair.revealTxid} />
					</div>
				),
			)}
		</>
	)
}

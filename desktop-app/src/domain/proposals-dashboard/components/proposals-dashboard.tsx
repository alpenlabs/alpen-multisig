import { ProposalBundleActions } from '@/domain/proposal-detail/components/proposal-bundle-actions'
import { useState, type ReactNode } from 'react'
import { Paginator } from '@/components/paginator'
import { PendingExpiryCountdown } from '@/components/pending-expiry-countdown'
import type { AsmBundle, UnknownUpdate } from '@/types/asm-admin'
import { UpdateDetails } from '@/domain/cancel-proposal/components/cancel-target-summary'
import type { Proposal } from '@/hooks/use-asm'
import {
	AlertTriangleIcon,
	CheckCircleEmeraldIcon,
	ChevronRightMutedIcon,
	ClockIcon,
	FileTextMutedIcon,
	SendIcon,
	SignaturePenMutedIcon,
	UndoIcon,
} from '@/assets/icons'
import { ActivationCountdown } from '@/domain/cancel-proposal/components/activation-countdown'
import { deriveProposalActions } from '@/domain/proposal-detail/model/derive-proposal-actions'
import { inferProposalTypeLabel } from '@/lib/proposal-type-label'
import { changedNothingActionIds } from '@/lib/safe-harbor-redundancy'
import {
	PROPOSAL_STATUS_STYLE,
	proposalDisplayStatus,
	outcomeExplanation,
	showsActivationCountdown,
	type DisplayStatus,
} from '@/lib/proposal-status'

const PAGE_SIZE = 10

type Tab = 'pending' | 'past'

type Queued = {
	unknownUpdates: (UnknownUpdate & { cancelProposal: AsmBundle | null })[]
	onCancelUpdate: (update: UnknownUpdate) => void
}

type Props = Queued & {
	authorityLabel: string
	/** Rendered above the header, inside the same column. Nothing is reserved when it is absent. */
	notice?: ReactNode
	errorNotice?: ReactNode
	signerPubkey: string | null
	currentBlockHeight: number | null
	/**
	 * The bridge's live safe harbor flag. Read on the two dashboards whose authority holds a lever
	 * that answers it; `false` elsewhere, which is also how a failed read degrades.
	 */
	safeHarborActivated: boolean
	quorumReached: Proposal[]
	pending: Proposal[]
	executedOrCanceled: Proposal[]
	expiredOrSkipped: Proposal[]
	isLoading: boolean

	onRefresh: () => void
	onCreateProposal: () => void
	onSignProposal: (actionId: string) => void
	onBroadcastProposal: (actionId: string) => void
	onViewProposal: (actionId: string) => void
	onCancelProposal: (actionId: string) => void
}

export function ProposalsDashboard({
	unknownUpdates,
	onCancelUpdate,
	authorityLabel,
	notice,
	errorNotice,
	signerPubkey,
	currentBlockHeight,
	safeHarborActivated,
	quorumReached,
	pending,
	executedOrCanceled,
	expiredOrSkipped,
	isLoading,

	onRefresh,
	onCreateProposal,
	onSignProposal,
	onBroadcastProposal,
	onViewProposal,
	onCancelProposal,
}: Props) {
	const [activeTab, setActiveTab] = useState<Tab>('pending')
	const [pastPage, setPastPage] = useState(1)

	const activeCount = quorumReached.length + pending.length + unknownUpdates.length
	const pastProposals = [...executedOrCanceled, ...expiredOrSkipped]
	// Over every past proposal, never the current page: which proposal activated the harbor is a
	// fact about the whole history.
	const changedNothing = changedNothingActionIds(pastProposals)
	const totalPastPages = Math.ceil(pastProposals.length / PAGE_SIZE)
	const pagedPastProposals = pastProposals.slice((pastPage - 1) * PAGE_SIZE, pastPage * PAGE_SIZE)

	const handleTabChange = (tab: Tab) => {
		setActiveTab(tab)
		setPastPage(1)
	}

	return (
		<section className="mx-auto w-full max-w-200">
			{notice ? <div className="mb-6">{notice}</div> : null}

			<div className="mb-6 flex items-end justify-between gap-4">
				<div>
					<h1 className="m-0 font-display text-display-md font-normal leading-[1.2] tracking-[-0.005em] text-[#0a0a0a]">
						Proposals
					</h1>
					<p className="m-0 mt-1 text-body-sm leading-normal text-[#6b7280]">
						Proposals you can sign, send, or review under {authorityLabel}.
					</p>
				</div>
				<div className="flex shrink-0 items-center gap-2">
					<ProposalBundleActions />
					<div className="group relative">
						<button
							type="button"
							aria-label="Refresh proposals"
							disabled={isLoading}
							className="inline-flex items-center justify-center rounded-lg border border-[#e5e7eb] bg-white p-2 text-[#6b7280] transition hover:border-[#d1d5db] hover:bg-[#f9fafb] active:scale-[0.97] disabled:opacity-50"
							onClick={onRefresh}
						>
							<UndoIcon width={16} height={16} className={isLoading ? 'animate-spin' : ''} />
						</button>
						<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
							Refresh proposals
						</span>
					</div>
					<button
						type="button"
						data-testid="e2e-dashboard-create-proposal"
						className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-[#0a0a0a] bg-[#0a0a0a] px-4 py-2 text-body font-medium text-white transition hover:bg-[#2a2a2a] active:scale-[0.98]"
						onClick={onCreateProposal}
					>
						<span aria-hidden="true">+</span>
						Create proposal
					</button>
				</div>
			</div>

			{errorNotice && <div className="mb-6">{errorNotice}</div>}
			{isLoading ? (
				<div className="rounded-xl border border-[#e5e7eb] bg-white px-4 py-3 text-body text-[#6b7280]">
					Loading proposals...
				</div>
			) : (
				<>
					{/* Tabs */}
					<div className="mb-5 flex gap-0.5 rounded-xl border border-[#e5e7eb] bg-bg-base p-1">
						{(['pending', 'past'] as Tab[]).map((tab) => (
							<button
								key={tab}
								type="button"
								className="flex-1 rounded-lg py-2 text-body-sm font-medium transition"
								style={
									activeTab === tab
										? { background: '#fff', color: '#0a0a0a', boxShadow: '0 1px 3px rgba(0,0,0,0.08)' }
										: { background: 'transparent', color: '#6b7280' }
								}
								onClick={() => handleTabChange(tab)}
							>
								{tab === 'pending' ? 'In progress' : 'Past'}
								{tab === 'pending' && 0 < activeCount && (
									<span
										className={[
											'ml-1.5 rounded-full px-1.5 py-0.5 text-[10px] font-semibold',
											activeTab === 'pending' ? 'bg-[#0a0a0a] text-white' : 'bg-[#e5e7eb] text-[#6b7280]',
										].join(' ')}
									>
										{activeCount}
									</span>
								)}
								{tab === 'past' && pastProposals.length > 0 && (
									<span
										className={[
											'ml-1.5 rounded-full px-1.5 py-0.5 text-[10px] font-semibold',
											activeTab === 'past' ? 'bg-[#0a0a0a] text-white' : 'bg-[#e5e7eb] text-[#6b7280]',
										].join(' ')}
									>
										{pastProposals.length}
									</span>
								)}
							</button>
						))}
					</div>

					{/* Tab content */}
					{activeTab === 'pending' ? (
						<PendingTab
							unknownUpdates={unknownUpdates}
							onCancelUpdate={onCancelUpdate}
							quorumReached={quorumReached}
							pending={pending}
							signerPubkey={signerPubkey}
							currentBlockHeight={currentBlockHeight}
							onSignProposal={onSignProposal}
							onBroadcastProposal={onBroadcastProposal}
							onViewProposal={onViewProposal}
							onCancelProposal={onCancelProposal}
						/>
					) : (
						<PastTab
							proposals={pagedPastProposals}
							changedNothing={changedNothing}
							safeHarborActivated={safeHarborActivated}
							totalProposals={pastProposals.length}
							page={pastPage}
							totalPages={totalPastPages}
							signerPubkey={signerPubkey}
							currentBlockHeight={currentBlockHeight}
							onPageChange={setPastPage}
							onSignProposal={onSignProposal}
							onBroadcastProposal={onBroadcastProposal}
							onViewProposal={onViewProposal}
							onCancelProposal={onCancelProposal}
						/>
					)}
				</>
			)}
		</section>
	)
}

function CancelSignatures({ cancel }: { cancel: AsmBundle }) {
	return (
		<div className="mt-3 flex items-center gap-2 rounded-lg border border-accent-border bg-highlight-surface px-3 py-2">
			<AlertTriangleIcon width={13} height={13} className="shrink-0 text-emphasis-soft" />
			<p className="m-0 flex-1 text-label text-[#6b7280]">
				<span className="font-semibold text-emphasis-soft">
					{cancel.signedBy.length} of {cancel.threshold}
				</span>{' '}
				cancellation signature{cancel.signedBy.length === 1 ? '' : 's'} collected
			</p>
		</div>
	)
}

function PendingTab({
	unknownUpdates,
	onCancelUpdate,
	quorumReached,
	pending,
	signerPubkey,
	currentBlockHeight,
	onSignProposal,
	onBroadcastProposal,
	onViewProposal,
	onCancelProposal,
}: Queued & {
	quorumReached: Proposal[]
	pending: Proposal[]
	signerPubkey: string | null
	currentBlockHeight: number | null
	onSignProposal: (actionId: string) => void
	onBroadcastProposal: (actionId: string) => void
	onViewProposal: (actionId: string) => void
	onCancelProposal: (actionId: string) => void
}) {
	if (unknownUpdates.length === 0 && quorumReached.length === 0 && pending.length === 0) {
		return (
			<div className="rounded-xl border border-[#e5e7eb] bg-white px-6 py-10 text-center">
				<div className="mx-auto mb-3 flex h-10 w-10 items-center justify-center rounded-full border border-[#e5e7eb] bg-bg-base">
					<ClockIcon width={18} height={18} className="block text-[#9ca3af]" />
				</div>
				<p className="m-0 text-body-sm font-medium text-[#374151]">No pending proposals</p>
				<p className="m-0 mt-1 text-label text-[#9ca3af]">
					New proposals will appear here once created. They need signatures before reaching quorum.
				</p>
			</div>
		)
	}

	return (
		<div className="flex flex-col gap-7">
			{unknownUpdates.map((update) => {
				const cancel = update.cancelProposal

				function handleCancel() {
					if (cancel && !update.isCancelable) {
						onViewProposal(cancel.bundleId)
						return
					}

					onCancelUpdate(update)
				}

				return (
					<div
						key={update.updateId + ':' + update.actionHex}
						data-testid="e2e-unknown-update-card"
						className="rounded-xl border border-[#e5e7eb] bg-white p-5"
					>
						<div className="flex items-start justify-between gap-3">
							<div>
								<p className="m-0 font-display text-heading text-[#121212]">{update.title}</p>
								<p className="m-0 mt-1 text-body-sm text-[#6b7280]">Not shared with this app</p>
							</div>
							<StatusBadge status="awaiting_enactment" />
						</div>
						<UpdateDetails actionHex={update.actionHex} details={update.details} />
						{cancel && (
							<button type="button" className="w-full text-left" onClick={() => onViewProposal(cancel.bundleId)}>
								<CancelSignatures cancel={cancel} />
							</button>
						)}
						<div className="mt-4 flex items-center justify-between gap-3 border-t border-[#eceff3] pt-3">
							<ActivationCountdown activationHeight={update.activationHeight} currentHeight={currentBlockHeight} />
							<button
								type="button"
								data-testid="e2e-unknown-update-cancel"
								className="shrink-0 rounded-xl border border-danger bg-white px-3 py-1.5 text-body-sm font-medium text-danger transition hover:bg-danger-surface"
								onClick={handleCancel}
							>
								{update.isCancelable ? 'Cancel' : 'View cancel'}
							</button>
						</div>
					</div>
				)
			})}
			{pending.length > 0 && (
				<ProposalGroup
					title="Pending"
					count={pending.length}
					groupIcon={<ClockIcon width={14} height={14} className="block text-[#6b7280]" />}
					proposals={pending}
					signerPubkey={signerPubkey}
					currentBlockHeight={currentBlockHeight}
					onSignProposal={onSignProposal}
					onBroadcastProposal={onBroadcastProposal}
					onViewProposal={onViewProposal}
					onCancelProposal={onCancelProposal}
				/>
			)}
			{quorumReached.length > 0 && (
				<ProposalGroup
					title="Quorum reached"
					count={quorumReached.length}
					groupIcon={<CheckCircleEmeraldIcon width={14} height={14} className="block" />}
					proposals={quorumReached}
					signerPubkey={signerPubkey}
					currentBlockHeight={currentBlockHeight}
					onSignProposal={onSignProposal}
					onBroadcastProposal={onBroadcastProposal}
					onViewProposal={onViewProposal}
					onCancelProposal={onCancelProposal}
				/>
			)}
		</div>
	)
}

function PastTab({
	proposals,
	totalProposals,
	page,
	totalPages,
	signerPubkey,
	currentBlockHeight,
	changedNothing,
	safeHarborActivated,
	onPageChange,
	onSignProposal,
	onBroadcastProposal,
	onViewProposal,
	onCancelProposal,
}: {
	proposals: Proposal[]
	totalProposals: number
	page: number
	totalPages: number
	signerPubkey: string | null
	currentBlockHeight: number | null
	/** Computed over every past proposal, not this page: pagination must not move the answer. */
	changedNothing: ReadonlySet<string>
	safeHarborActivated: boolean
	onPageChange: (page: number) => void
	onSignProposal: (actionId: string) => void
	onBroadcastProposal: (actionId: string) => void
	onViewProposal: (actionId: string) => void
	onCancelProposal: (actionId: string) => void
}) {
	if (totalProposals === 0) {
		return (
			<div className="rounded-xl border border-[#e5e7eb] bg-white px-6 py-10 text-center">
				<div className="mx-auto mb-3 flex h-10 w-10 items-center justify-center rounded-full border border-[#e5e7eb] bg-bg-base">
					<FileTextMutedIcon width={18} height={18} className="block text-[#9ca3af]" />
				</div>
				<p className="m-0 text-body-sm font-medium text-[#374151]">No past proposals</p>
				<p className="m-0 mt-1 text-label text-[#9ca3af]">Enacted, canceled, and expired proposals will appear here.</p>
			</div>
		)
	}

	return (
		<div className="flex flex-col gap-2.5">
			{proposals.map((proposal) => (
				<ProposalCard
					key={proposal.bundleId}
					proposal={proposal}
					signerPubkey={signerPubkey}
					currentBlockHeight={currentBlockHeight}
					changedNothing={changedNothing.has(proposal.bundleId)}
					safeHarborActivated={safeHarborActivated}
					onSignProposal={onSignProposal}
					onBroadcastProposal={onBroadcastProposal}
					onViewProposal={onViewProposal}
					onCancelProposal={onCancelProposal}
				/>
			))}
			<Paginator page={page} totalPages={totalPages} onPageChange={onPageChange} />
		</div>
	)
}

function ProposalGroup({
	title,
	count,
	groupIcon,
	proposals,
	signerPubkey,
	currentBlockHeight,
	onSignProposal,
	onBroadcastProposal,
	onViewProposal,
	onCancelProposal,
}: {
	title: string
	count: number
	groupIcon: ReactNode
	proposals: Proposal[]
	signerPubkey: string | null
	currentBlockHeight: number | null
	onSignProposal: (actionId: string) => void
	onBroadcastProposal: (actionId: string) => void
	onViewProposal: (actionId: string) => void
	onCancelProposal: (actionId: string) => void
}) {
	const [open, setOpen] = useState(true)

	return (
		<section>
			<button
				type="button"
				className="mb-1.5 flex w-full items-center gap-2 bg-transparent border-none p-0 py-2 cursor-pointer"
				onClick={() => setOpen((o) => !o)}
			>
				<ChevronRightMutedIcon
					width={14}
					height={14}
					className="shrink-0 transition-transform duration-150 ease-out"
					style={{ transform: open ? 'rotate(90deg)' : 'rotate(0deg)' }}
				/>
				{groupIcon}
				<h2
					className="m-0 text-body-sm font-semibold uppercase tracking-wider"
					style={{ color: '#6b7280', fontFamily: 'inherit' }}
				>
					{title}
					<span className="ml-1.5 font-normal">· {count}</span>
				</h2>
			</button>

			{open && (
				<div className="flex flex-col gap-2.5">
					{proposals.map((proposal) => (
						<ProposalCard
							key={proposal.bundleId}
							proposal={proposal}
							signerPubkey={signerPubkey}
							currentBlockHeight={currentBlockHeight}
							// Only an enacted proposal can have changed nothing, and this group never holds one.
							changedNothing={false}
							// Nor a superseded one, which is the only status the flag says anything about here.
							safeHarborActivated={false}
							onSignProposal={onSignProposal}
							onBroadcastProposal={onBroadcastProposal}
							onViewProposal={onViewProposal}
							onCancelProposal={onCancelProposal}
						/>
					))}
				</div>
			)}
		</section>
	)
}

function ProposalCard({
	proposal,
	signerPubkey,
	currentBlockHeight,
	changedNothing,
	safeHarborActivated,
	onSignProposal,
	onBroadcastProposal,
	onViewProposal,
	onCancelProposal,
}: {
	proposal: Proposal
	signerPubkey: string | null
	currentBlockHeight: number | null
	/** Enacted, but the safe harbor was already active — see `changedNothingActionIds`. */
	changedNothing: boolean
	/** The bridge's live flag, which decides why a superseded rotation is superseded. */
	safeHarborActivated: boolean
	onSignProposal: (actionId: string) => void
	onBroadcastProposal: (actionId: string) => void
	onViewProposal: (actionId: string) => void
	onCancelProposal: (actionId: string) => void
}) {
	const [hovered, setHovered] = useState(false)
	const requiredSignatures = proposal.threshold
	const collectedSignatures = proposal.signedBy.length
	const signaturesProgress =
		requiredSignatures === 0 ? 0 : Math.min((collectedSignatures / requiredSignatures) * 100, 100)
	const proposalTitle = proposal.title
	const proposalTypeLabel = inferProposalTypeLabel(proposal)
	const { hasQuorum, canSign, canBroadcast, canCancel } = deriveProposalActions(proposal, signerPubkey)
	const explanation = outcomeExplanation(proposal, safeHarborActivated)
	const awaitingEnactment = proposal.status === 'awaiting_enactment'

	const signButton = canSign ? (
		<button
			type="button"
			data-testid="e2e-proposal-sign-button"
			className="inline-flex items-center rounded-xl border border-[#111827] bg-[#111827] px-4 py-2 text-body font-medium text-white transition hover:bg-black"
			onClick={(e) => {
				e.stopPropagation()
				onSignProposal(proposal.bundleId)
			}}
		>
			Sign
		</button>
	) : null

	return (
		<div
			className="group"
			style={{
				background: hovered ? 'var(--color-bg-surface)' : '#fff',
				border: `1px solid ${hovered ? 'var(--color-border-accent)' : 'var(--color-border)'}`,
				borderRadius: 12,
				padding: '18px 20px',
				cursor: 'pointer',
				transition: 'all 150ms ease',
				transform: hovered ? 'translateY(-1px)' : 'translateY(0)',
			}}
			onMouseEnter={() => setHovered(true)}
			onMouseLeave={() => setHovered(false)}
			onClick={() => onViewProposal(proposal.bundleId)}
		>
			<div className="flex items-start justify-between gap-3">
				<div className="min-w-0 flex-1">
					<p className="m-0 font-display text-heading leading-[1.3] text-[#121212]">{proposalTitle}</p>
					<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
						#{proposal.seqNo} · {proposalTypeLabel} · Created{' '}
						{new Date(proposal.createdAtUnixSeconds * 1000).toLocaleDateString(undefined, {
							year: 'numeric',
							month: 'short',
							day: 'numeric',
						})}
						{proposal.targetProposal && (
							<>
								{' '}
								· Cancels <span className="font-mono">{proposal.targetProposal.bundleId.slice(0, 8)}…</span>
							</>
						)}
					</p>
				</div>
				<StatusBadge status={proposalDisplayStatus(proposal)} />
			</div>

			<div className="mt-4">
				<div className="mb-1.5 flex items-baseline justify-between gap-3">
					<p className="m-0 text-body-sm text-[#121212]">Signatures</p>
					<p className="m-0 text-body-sm font-medium text-[#121212]">
						{collectedSignatures} / {requiredSignatures} <span className="font-normal text-[#6b7280]">signed</span>
					</p>
				</div>

				<div className="h-1.75 rounded-full bg-[#ebedf0]">
					<div
						className="h-1.75 rounded-full transition-all"
						style={{
							width: `${signaturesProgress}%`,
							background: hasQuorum ? '#0f9d7a' : '#111827',
						}}
					/>
				</div>

				{proposal.cancelProposal && <CancelSignatures cancel={proposal.cancelProposal} />}

				{(proposal.status === 'pending' || proposal.status === 'approved') && (
					<div className="mt-1.5">
						<PendingExpiryCountdown
							createdAtMs={proposal.createdAtUnixSeconds * 1000}
							expiresAtMs={proposal.expiresAtUnixSeconds * 1000}
						/>
					</div>
				)}
			</div>

			{changedNothing && (
				<div className="mt-4 border-t border-[#eceff3] pt-3">
					<p className="m-0 text-body font-medium text-[#111827]">Changed nothing on chain</p>
					<p className="m-0 mt-1 text-label text-[#6b7280]">
						The bridge was already in safe harbor when this executed. It consumed a council sequence number and its
						fees, and left the state as it found it.
					</p>
				</div>
			)}

			{canBroadcast ? (
				<div className="mt-4 flex items-center justify-between gap-3 border-t border-[#eceff3] pt-3">
					<p className="m-0 inline-flex items-center gap-1.5 text-body font-medium text-[#0f9d7a]">
						<CheckCircleEmeraldIcon width={15} height={15} className="block shrink-0" />
						Quorum reached — ready to send
					</p>
					<div className="flex shrink-0 items-center gap-2">
						{signButton}
						<button
							type="button"
							className="inline-flex items-center gap-1.5 rounded-xl border border-[#111827] bg-[#111827] px-4 py-2 text-body font-medium text-white transition hover:bg-black"
							onClick={(e) => {
								e.stopPropagation()
								onBroadcastProposal(proposal.bundleId)
							}}
							data-testid="e2e-proposal-broadcast-button"
						>
							<SendIcon width={14} height={14} />
							Send
						</button>
					</div>
				</div>
			) : awaitingEnactment ? (
				<div className="mt-4 border-t border-[#eceff3] pt-3">
					<div className="flex items-start justify-between gap-3">
						<div>
							<p className="m-0 text-body font-medium text-[#0f9d7a]">Awaiting ASM enactment</p>
							{/* The tip has to be known as well: this countdown replaces the refresh line, and one
							    that can only say "activation in block N" tells a signer neither how far away that
							    is nor what to do next. The detail screen needs no such term — there the countdown
							    is an extra block and displaces nothing. */}
							{proposal.activationHeight !== null &&
							currentBlockHeight !== null &&
							showsActivationCountdown(proposal) ? (
								<div className="mt-1">
									<ActivationCountdown
										activationHeight={proposal.activationHeight}
										currentHeight={currentBlockHeight}
									/>
								</div>
							) : (
								<p className="m-0 mt-1 text-label text-[#6b7280]">Refresh to check whether the ASM has applied it.</p>
							)}
						</div>
						{canCancel && (
							<button
								type="button"
								className="shrink-0 rounded-xl border border-danger bg-white px-3 py-1.5 text-body-sm font-medium text-danger transition hover:bg-danger-surface"
								onClick={(e) => {
									e.stopPropagation()
									onCancelProposal(proposal.bundleId)
								}}
							>
								Cancel
							</button>
						)}
					</div>
				</div>
			) : explanation ? (
				<div className="mt-4 border-t border-[#eceff3] pt-3">
					<p className="m-0 text-body font-medium text-[#111827]">{PROPOSAL_STATUS_STYLE[proposal.status].label}</p>
					<p className="m-0 mt-1 text-label text-[#6b7280]">{explanation}</p>
				</div>
			) : hasQuorum ? (
				<div className="mt-4 flex items-center justify-between gap-3 border-t border-[#eceff3] pt-3">
					<p className="m-0 inline-flex items-center gap-1.5 text-body font-medium text-[#0f9d7a]">
						<CheckCircleEmeraldIcon width={15} height={15} className="block shrink-0" />
						Quorum reached
					</p>
					{signButton}
				</div>
			) : (
				<div className="mt-4 flex items-center justify-between gap-3 border-t border-[#eceff3] pt-3">
					<p className="m-0 flex items-center gap-1 text-label text-[#6b7280]">
						<SignaturePenMutedIcon width={12} height={12} className="block shrink-0" />
						{collectedSignatures} {collectedSignatures === 1 ? 'signature' : 'signatures'} collected
					</p>
					{signButton}
				</div>
			)}
		</div>
	)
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

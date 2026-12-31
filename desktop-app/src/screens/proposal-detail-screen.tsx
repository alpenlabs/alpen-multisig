import { useAsm } from '@/hooks/use-asm'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { ShieldAccentIcon } from '@/assets/icons'
import { ActivationCountdown } from '@/domain/cancel-proposal/components/activation-countdown'
import { PendingExpiryCountdown } from '@/components/pending-expiry-countdown'
import { ProposalDetail } from '@/domain/proposal-detail/components/proposal-detail'
import { useDecodedProposal } from '@/domain/proposal-detail/hooks/use-decoded-proposal'
import { useSession } from '@/hooks/use-session'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import { authorityLabelForRole } from '@/lib/authority-label'
import {
	outcomeExplanation,
	proposalStatusStyle,
	isTerminalProposalStatus,
	showsActivationCountdown,
} from '@/lib/proposal-status'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function ProposalDetailScreen() {
	const navigate = useNavigate()

	const { actionId } = useParams<{ actionId: string }>()
	const { wallet, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const { overview, proposals, signerPubkey, notice } = useAsm()
	const proposal = proposals.find((bundle) => bundle.bundleId === actionId) ?? null
	const isLoading = !overview
	const currentBlockHeight = overview?.asmHeight ?? null
	const authorityLabel = authorityLabelForRole(selectedRole)
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)

	const decodedData = useDecodedProposal(proposal)
	if (proposal?.target) return <Navigate to={'/proposals/' + actionId + '/cancel'} replace />
	async function handleBack() {
		await disconnectSession()
	}

	if (wallet === null) {
		return <Navigate to="/" replace />
	}

	if (actionId === undefined) {
		return <Navigate to="/proposals" replace />
	}

	return (
		<ScreenShell
			authorityBadge={
				<span className="inline-flex items-center gap-1.5 rounded-md border border-accent-border bg-bg-surface px-2.5 py-1.25 text-label font-medium text-accent-hover">
					<ShieldAccentIcon width={12} height={12} className="block shrink-0" />
					{authorityLabel}
				</span>
			}
			headerContent={
				<>
					<WalletSessionControl
						panel={panel}
						sessionTimeLabel={sessionTimeLabel}
						sessionWarning={sessionWarning}
						adminId={adminId}
					/>
					<DisconnectButton onClick={() => void handleBack()} />
				</>
			}
		>
			<div className="mx-auto w-full max-w-190">
				<Breadcrumbs />
				{notice}

				<h1 className="m-0 mt-3 font-display text-[44px] leading-[1.05] tracking-[-0.01em] text-[#0a0a0a]">
					Proposal detail
				</h1>
				<p className="m-0 mt-1 text-body-sm text-[#6b7280]">Review signatures, action payload, and status.</p>

				<div className="mt-6">
					{isLoading && (
						<div className="animate-pulse space-y-3 rounded-xl border border-[#e5e7eb] bg-white p-6 shadow-sm">
							<div className="h-7 w-48 rounded-lg bg-[#f3f4f6]" />
							<div className="h-4 w-64 rounded-md bg-[#f3f4f6]" />
							<div className="mt-4 h-1.5 w-full rounded-full bg-[#f3f4f6]" />
							<div className="mt-6 h-20 w-full rounded-lg bg-[#f3f4f6]" />
						</div>
					)}

					{!isLoading && !proposal && <p>Bundle not found.</p>}
					{proposal && (
						<>
							<ProposalDetail
								key={proposal.bundleId}
								proposal={proposal}
								signerPubkey={signerPubkey}
								decodedData={decodedData}
								onSign={() => navigate(`/proposals/${actionId}/sign`)}
								onBroadcast={() => navigate(`/proposals/${actionId}/broadcast`)}
							/>

							{/* Expiry countdown for pending proposals */}
							{(proposal.status === 'pending' || proposal.status === 'approved') && (
								<div className="mt-4 rounded-xl border border-accent-border bg-highlight-surface px-4 py-3">
									<PendingExpiryCountdown
										createdAtMs={proposal.createdAtUnixSeconds * 1000}
										expiresAtMs={proposal.expiresAtUnixSeconds * 1000}
									/>
								</div>
							)}

							{/* Activation countdown. The null check repeats one the predicate already makes —
							    it is what narrows the prop below; the rule itself lives in `lib`. */}
							{proposal.activationHeight !== null && showsActivationCountdown(proposal) && (
								<div className="mt-4 rounded-xl border border-accent-border bg-highlight-surface px-4 py-3">
									<ActivationCountdown
										activationHeight={proposal.activationHeight}
										currentHeight={currentBlockHeight}
									/>
								</div>
							)}

							{/* Cancel banner — copy follows the cancel's status; the link always opens it */}
							{proposal.cancelProposal !== null && (
								<div
									className={[
										'mt-4 flex items-center justify-between gap-3 rounded-xl border px-4 py-3',
										proposal.cancelProposal.unverified
											? 'border-[#e5e7eb] bg-white text-[#6b7280]'
											: 'border-accent-border bg-highlight-surface text-emphasis-soft',
									].join(' ')}
								>
									<p className="m-0 text-body-sm">
										{isTerminalProposalStatus(proposal.cancelProposal.status) ? (
											<>
												Cancellation {proposalStatusStyle(proposal.cancelProposal).label.toLowerCase()} —{' '}
												{proposal.cancelProposal.signedBy.length} / {proposal.cancelProposal.threshold} cancel
												signatures collected.{' '}
												{proposal.cancelProposal.unverified && outcomeExplanation(proposal.cancelProposal, false)}
											</>
										) : (
											<>
												⚠ Cancellation in progress — {proposal.cancelProposal.signedBy.length} /{' '}
												{proposal.cancelProposal.threshold} cancel signatures collected.
											</>
										)}
									</p>
									<button
										type="button"
										className="shrink-0 text-body-sm font-medium text-emphasis-soft transition hover:text-emphasis"
										onClick={() => navigate(`/proposals/${proposal.cancelBundleId}/cancel`)}
									>
										View cancel →
									</button>
								</div>
							)}

							{/* Cancel CTA */}
							{proposal.isCancelable && (
								<button
									type="button"
									className="mt-4 w-full rounded-xl border border-danger bg-white px-4 py-2.5 text-body font-medium text-danger transition hover:bg-danger-surface"
									onClick={() => navigate(`/proposals/${actionId}/cancel`)}
								>
									Cancel this proposal
								</button>
							)}
						</>
					)}
				</div>
			</div>
		</ScreenShell>
	)
}

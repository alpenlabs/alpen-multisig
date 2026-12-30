import { useAsm } from '@/hooks/use-asm'
import { OwnSends } from '@/domain/proposal-detail/components/proposal-detail'
import { PendingExpiryCountdown } from '@/components/pending-expiry-countdown'
import { ProposalBundleActions } from '@/domain/proposal-detail/components/proposal-bundle-actions'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { ShieldAccentIcon } from '@/assets/icons'
import { ActivationCountdown } from '@/domain/cancel-proposal/components/activation-countdown'
import { CancelDetailsCard } from '@/domain/cancel-proposal/components/cancel-details-card'
import { EmbeddedTarget, CancelTargetSummary } from '@/domain/cancel-proposal/components/cancel-target-summary'
import { useDecodedProposal } from '@/domain/proposal-detail/hooks/use-decoded-proposal'
import { useSession } from '@/hooks/use-session'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import { authorityLabelForRole } from '@/lib/authority-label'
import { deviceCopy } from '@/lib/device-copy'
import {
	isVerifiedEnacted,
	outcomeExplanation,
	proposalStatusStyle,
	showsActivationCountdown,
} from '@/lib/proposal-status'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function CancelProposalScreen() {
	const navigate = useNavigate()

	const { actionId } = useParams<{ actionId: string }>()
	const { wallet, adapter, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const { overview, proposals, signerPubkey, notice } = useAsm()
	const selected = proposals.find((bundle) => bundle.bundleId === actionId)
	const cancel = selected?.target ? selected : null
	const proposal = cancel ? cancel.targetProposal : (selected ?? null)
	const isLoading = !overview
	const currentBlockHeight = overview?.asmHeight ?? null
	const authorityLabel = authorityLabelForRole(selectedRole)
	const signerLabel = deviceCopy(adapter.vendor).label
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)

	const decodedData = useDecodedProposal(proposal)
	async function handleBack() {
		await disconnectSession()
	}

	if (wallet === null) return <Navigate to="/" replace />
	if (actionId === undefined) return <Navigate to="/proposals" replace />

	if (!isLoading && !cancel && !proposal?.isCancelable) return <Navigate to="/proposals" replace />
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
					Cancel proposal
				</h1>
				<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
					Collect cancel signatures and broadcast to remove the queued update before it activates.
				</p>

				<div className="mt-6 space-y-4">
					{isLoading && (
						<div className="animate-pulse space-y-3 rounded-xl border border-[#e5e7eb] bg-white p-6 shadow-sm">
							<div className="h-7 w-48 rounded-lg bg-[#f3f4f6]" />
							<div className="h-4 w-64 rounded-md bg-[#f3f4f6]" />
						</div>
					)}

					{/* Target already enacted — cancellation no longer possible */}
					{proposal && isVerifiedEnacted(proposal) && (
						<div className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
							<p className="m-0 text-body font-medium text-danger-deep">
								This proposal has already been enacted. Cancellation is no longer possible.
							</p>
						</div>
					)}
					{proposal?.unverified && (
						<div className="rounded-xl border border-[#e5e7eb] bg-white px-4 py-3">
							<p className="m-0 text-body font-medium text-[#374151]">
								Status of the proposal being cancelled: {proposalStatusStyle(proposal).label}
							</p>
							<p className="m-0 mt-1 text-label text-[#6b7280]">{outcomeExplanation(proposal, false)}</p>
						</div>
					)}

					{/* Activation countdown. The null check narrows the prop below; the rule itself
							    lives in `lib` (shared with the detail screen). */}
					{proposal && proposal.activationHeight !== null && showsActivationCountdown(proposal) && (
						<div className="rounded-xl border border-accent-border bg-highlight-surface px-4 py-3">
							<ActivationCountdown activationHeight={proposal.activationHeight} currentHeight={currentBlockHeight} />
						</div>
					)}

					{/* Target proposal summary */}
					{proposal ? (
						<CancelTargetSummary proposal={proposal} decodedData={decodedData} />
					) : (
						cancel?.target && <EmbeddedTarget key={cancel.bundleId} {...cancel.target} />
					)}
					{cancel && (
						<>
							<CancelDetailsCard
								cancelProposal={cancel}
								targetActionId={proposal?.bundleId ?? null}
								allSigners={overview?.signers ?? []}
								signerPubkey={signerPubkey}
								walletVendor={adapter.vendor}
								onSign={() => navigate(`/proposals/${actionId}/cancel/sign`)}
								onBroadcast={() => navigate(`/proposals/${actionId}/cancel/broadcast`)}
							/>
							<OwnSends proposal={cancel} />
							{(cancel.status === 'pending' || cancel.status === 'approved') && (
								<PendingExpiryCountdown
									createdAtMs={cancel.createdAtUnixSeconds * 1000}
									expiresAtMs={cancel.expiresAtUnixSeconds * 1000}
								/>
							)}
							<ProposalBundleActions bundleId={cancel.bundleId} />
						</>
					)}
					{!cancel && proposal?.isCancelable && (
						<div className="rounded-xl border border-[#e5e7eb] bg-white px-6 py-5 shadow-sm">
							<p className="m-0 text-body-sm text-[#6b7280]">
								No cancel proposal initiated yet. Sign with your {signerLabel} to start collecting cancel signatures.
							</p>
							<button
								type="button"
								className="mt-4 w-full rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black"
								onClick={() => navigate(`/proposals/${actionId}/cancel/sign`)}
							>
								Initiate cancel
							</button>
						</div>
					)}
				</div>
			</div>
		</ScreenShell>
	)
}

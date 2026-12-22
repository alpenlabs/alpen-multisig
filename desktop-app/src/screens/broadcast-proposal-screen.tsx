import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { ShieldAccentIcon } from '@/assets/icons'
import { SafeHarborNote } from '@/components/safe-harbor-note'
import { BroadcastDetailsCard } from '@/domain/broadcast-proposal/components/broadcast-details-card'
import { BroadcastFundingSignerBanner } from '@/domain/broadcast-proposal/components/broadcast-funding-signer-banner'
import { useBroadcastProposal } from '@/domain/broadcast-proposal/hooks/use-broadcast-proposal'
import { useBroadcastAdminWallet } from '@/domain/broadcast-proposal/hooks/use-broadcast-admin-wallet'
import { SendManuallyPanel } from '@/domain/broadcast-proposal/components/send-manually-panel'
import { HexCopyRow } from '@/domain/broadcast-proposal/components/hex-copy-row'
import { useAsm } from '@/hooks/use-asm'
import { useFeePresets } from '@/domain/fee-selection/hooks/use-fee-presets'
import { FeeRateSelector } from '@/domain/fee-selection/components/fee-rate-selector'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSafeHarborActivated } from '@/hooks/use-safe-harbor-status'
import { DEFCON_COPY, defconLevelOf } from '@/lib/defcon-copy'
import { useSession } from '@/hooks/use-session'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import { authorityLabelForRole } from '@/lib/authority-label'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function BroadcastProposalScreen() {
	const navigate = useNavigate()
	const { actionId } = useParams<{ actionId: string }>()
	const { proposals, notice, overview, refresh } = useAsm()
	const proposal = proposals.find((bundle) => bundle.bundleId === actionId) ?? null
	const { wallet, adapter, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const { backendSignerKind, isAdminWalletMode, cardProps } = useBroadcastAdminWallet(adapter.vendor)

	const authorityLabel = authorityLabelForRole(selectedRole)

	const panel = useWalletPanelData(isAdminWalletMode)
	const adminId = useSessionAdminId(wallet)

	// `null` until presets load: prepare/broadcast stay blocked so we never fall back to a silent default rate.
	const feeState = useFeePresets()
	const feeRateSatPerKvb = feeState.status === 'ready' ? feeState.satPerKvb : null

	const { preview, result, error, sendError, failure, sending, broadcast } = useBroadcastProposal(
		proposal,
		feeRateSatPerKvb,
		cardProps.adminWalletInfo?.balanceSats,
	)
	const selector =
		feeState.status === 'ready' ? (
			<FeeRateSelector
				preview={preview}
				presets={feeState.presets}
				selection={feeState.selection}
				onSelectPreset={(preset) => {
					feeState.setPreset(preset)
					void refresh()
				}}
				onSetCustomRate={(rate) => {
					feeState.setCustomRate(rate)
					void refresh()
				}}
			/>
		) : null

	// Read live from the node, exactly like the create and sign screens: the note states a fact
	// about the chain, so rendering it on a bridge that is *not* in safe harbor tells the council
	// the emergency lever they are about to pull is pointless when it is not.
	const defconLevel = defconLevelOf(proposal?.actionType)
	const safeHarborActivated = useSafeHarborActivated(defconLevel !== null)

	async function handleBack() {
		await disconnectSession()
	}

	if (wallet === null) {
		return <Navigate to="/" replace />
	}

	if (actionId === undefined || (overview && !proposal)) {
		return <Navigate to="/proposals" replace />
	}

	const isLoading = !preview && !error && !sendError && feeState.status !== 'error' && !result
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
					{proposal?.target ? 'Send cancel tx' : 'Send proposal'}
				</h1>
				<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
					{proposal?.target
						? 'Cancel signatures have reached quorum. Review the commit details, then send to remove the queued update.'
						: 'Quorum has been reached. Review the commit details, then send via the commit/reveal flow.'}
				</p>
				<div className="mt-6 space-y-4">
					<BroadcastFundingSignerBanner backendSignerKind={backendSignerKind} connectVendor={adapter.vendor} />

					{/* The last screen before the fees are spent. The Defcon levers only: no other action
					    reads on a bridge-wide state, and only when the chain says the harbor is up. */}
					{defconLevel !== null && safeHarborActivated && (
						<SafeHarborNote>{DEFCON_COPY[defconLevel].broadcastSafeHarborNote}</SafeHarborNote>
					)}

					{isLoading && (
						<div className="animate-pulse space-y-3 rounded-xl border border-[#e5e7eb] bg-white p-6 shadow-sm">
							<div className="h-7 w-48 rounded-lg bg-[#f3f4f6]" />
							<div className="h-4 w-32 rounded-md bg-[#f3f4f6]" />
							<div className="mt-4 h-1.5 w-full rounded-full bg-[#f3f4f6]" />
							<div className="mt-6 h-10 w-full rounded-xl bg-[#f3f4f6]" />
						</div>
					)}

					{!result &&
						!failure &&
						(preview ? (
							<BroadcastDetailsCard
								{...cardProps}
								bundle={preview}
								feeRateSatPerKvb={feeRateSatPerKvb}
								proposal={proposal}
								walletVendor={adapter.vendor}
								onBroadcast={() => void broadcast()}
								isBroadcasting={sending}
								targetQueued={proposal?.target?.queued}
								feeSelector={selector}
							/>
						) : (
							error && selector
						))}
					{(error || feeState.status === 'error') && (
						<div
							role="alert"
							className="rounded-xl border border-danger-border bg-danger-surface p-4 text-body text-danger-deep"
						>
							{error || (feeState.status === 'error' && feeState.message)}
						</div>
					)}
					{(sendError || result) && (
						<div
							className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm"
							data-testid={result ? 'e2e-broadcast-done-banner' : undefined}
						>
							<div className="border-b border-[#f3f4f6] px-6 py-4">
								<h3 className="m-0 text-body-lg font-semibold text-[#111827]">{result ? 'Sent' : 'Send failed'}</h3>
							</div>
							<div className="space-y-3 p-6">
								{result ? (
									<>
										<HexCopyRow label="Commit TXID" value={result.commitTxid} />
										<HexCopyRow label="Reveal TXID" value={result.revealTxid} />
										<button
											type="button"
											className="mt-3 inline-flex items-center rounded-md border border-[#065f46] bg-white px-3 py-1.5 text-label font-medium text-[#065f46] transition hover:bg-[#f0fdf4]"
											onClick={() => navigate('/proposals')}
										>
											Back to proposals
										</button>
									</>
								) : (
									<>
										<div role="alert" className="rounded-lg border border-danger-border bg-danger-surface px-4 py-3">
											<p className="m-0 text-body-sm text-danger-strong">{sendError}</p>
										</div>
										{failure && <SendManuallyPanel error={failure} />}
									</>
								)}
							</div>
						</div>
					)}
				</div>
			</div>
		</ScreenShell>
	)
}

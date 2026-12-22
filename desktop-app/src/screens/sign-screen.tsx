import { useAsm } from '@/hooks/use-asm'
import { asmAdmin } from '@/api/asm-admin'
import { deriveProposalActions } from '@/domain/proposal-detail/model/derive-proposal-actions'
import { useEffect, useMemo, useState } from 'react'
import { PendingExpiryCountdown } from '@/components/pending-expiry-countdown'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { authorityFromRole } from '@/api/orchestrator-auth'
import { authorityLabelForRole } from '@/lib/authority-label'
import { multisigUpdateTargetAuthority } from '@/lib/multisig-update-target'
import { inferProposalTypeLabel } from '@/lib/proposal-type-label'
import { computeSighash, decodeActionHex, type DecodedAction } from '@/api/signing'
import { ShieldAccentIcon } from '@/assets/icons'
import { assertWalletPubkeyBinding } from '@/domain/sign-proposal/wallet-binding'
import { SignProposalView } from '@/domain/sign-proposal/components/sign-proposal-view'
import { useDeviceSigningMessage } from '@/hooks/use-device-signing-message'
import { useCurrentThreshold } from '@/domain/sign-proposal/hooks/use-current-threshold'
import { deviceSigningDisplay, signingMessageSection } from '@/lib/device-signing-display'
import { deviceCopy } from '@/lib/device-copy'
import { useSession } from '@/hooks/use-session'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import type { SignSighashResult } from '@/wallet/types'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function SignScreen() {
	const navigate = useNavigate()
	const { actionId } = useParams<{ actionId: string }>()
	const { wallet, adapter, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)
	const [isSigning, setIsSigning] = useState(false)
	const { authority, overview, proposals, signerPubkey, refresh, notice } = useAsm()
	const proposal = proposals.find((bundle) => bundle.bundleId === actionId) ?? null
	const isLoading = !overview
	const [sighashHex, setSighashHex] = useState('')
	const [loadError, setLoadError] = useState<string | null>(null)
	const [signError, setSignError] = useState<string | null>(null)
	const [signResult, setSignResult] = useState<SignSighashResult | null>(null)

	const [decodedAction, setDecodedAction] = useState<DecodedAction | null>(null)
	const [showQuorumPrompt, setShowQuorumPrompt] = useState(false)

	const authorityLabel = authorityLabelForRole(selectedRole)

	const { alreadySigned: signerAlreadySigned, canSign } = proposal
		? deriveProposalActions(proposal, signerPubkey)
		: { alreadySigned: false, canSign: false }
	const proposalTypeLabel = useMemo(() => {
		if (proposal === null) return 'Proposal update'
		return inferProposalTypeLabel(proposal)
	}, [proposal])

	const proposalTitle = proposal?.title ?? 'Proposal'
	const decodedActionHex = proposal?.actionHex ?? ''
	const {
		message: deviceMessage,
		messageHash: deviceMessageHash,
		error: messageError,
	} = useDeviceSigningMessage(proposal?.seqNo ?? null, decodedActionHex || null)
	// Despite its name, useCurrentThreshold reads the TARGET's threshold, not the signing
	// threshold — its only consumer compares it to action.newThreshold (multisig-update-changes.ts).
	// For a council rotation the target authority (action.role) differs from the signing role, so
	// this must be disabled rather than compare the council's proposed threshold against the
	// administrator's current one. Disabled yields null, which multisig-update-changes.ts:20-23
	// documents as the safe direction: the "New threshold" row is then always shown.
	const currentThreshold = useCurrentThreshold(
		authorityFromRole(selectedRole),
		multisigUpdateTargetAuthority(decodedAction) === authorityFromRole(selectedRole),
	)
	const deviceDisplay = deviceSigningDisplay(adapter.vendor, {
		message: deviceMessage,
		messageHash: deviceMessageHash,
	})

	useEffect(() => {
		let mounted = true
		setSighashHex('')
		setLoadError(null)
		setDecodedAction(null)
		if (!decodedActionHex || !proposal?.seqNo) return
		void Promise.all([computeSighash(proposal.seqNo, decodedActionHex), decodeActionHex(decodedActionHex)]).then(
			([digest, action]) => {
				if (!mounted) return
				if (!digest.ok) {
					setLoadError(digest.error)
					return
				}
				setSighashHex(digest.data.sighashHex)
				setDecodedAction(action.ok ? action.data : { kind: 'unknown', rawHex: decodedActionHex })
			},
		)
		return () => {
			mounted = false
		}
	}, [decodedActionHex, proposal?.seqNo])

	async function handleBack() {
		await disconnectSession()
	}

	async function handleSignWithHw() {
		if (!proposal || !signerPubkey || !canSign) {
			setSignError(
				signerAlreadySigned
					? 'You already signed this proposal. Additional signatures from the same signer are not allowed.'
					: 'This proposal is no longer open and cannot be signed.',
			)
			return
		}
		if (!deviceMessage || sighashHex.length === 0) {
			setSignError('Sighash is not available yet. Please retry loading this proposal.')
			return
		}
		setIsSigning(true)
		setSignError(null)
		setSignResult(null)
		try {
			const signed = await adapter.signSighash(sighashHex, {
				seqno: proposal.seqNo,
				actionHex: decodedActionHex,
			})
			assertWalletPubkeyBinding(signerPubkey, signed.publicKeyHex)
			const approved = await asmAdmin('asm_admin_sign', {
				authority,
				bundleId: proposal.bundleId,
				signerPubkey,
				signatureHex: signed.signatureHex,
			})
			if (!approved.ok) throw new Error(approved.error)
			setSignResult(signed)
			const updated = await refresh()
			if (updated?.bundles.find((bundle) => bundle.bundleId === proposal.bundleId)?.status === 'approved') {
				setShowQuorumPrompt(true)
			} else {
				navigate('/proposals')
			}
		} catch (e) {
			setSignError(String(e))
			void refresh()
		} finally {
			setIsSigning(false)
		}
	}

	if (proposal?.target) return <Navigate to={'/proposals/' + actionId + '/cancel/sign'} replace />
	if (!isLoading && !proposal) return <Navigate to="/proposals" replace />
	if (wallet === null) {
		return <Navigate to="/" replace />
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
					Sign proposal
				</h1>
				<p className="m-0 mt-1 text-body-sm text-[#6b7280]">{deviceCopy(adapter.vendor).reviewPrompt}</p>

				{isLoading ? (
					<div className="mt-5 rounded-xl border border-[#e5e7eb] bg-white px-4 py-3 text-body text-[#6b7280]">
						Loading proposal...
					</div>
				) : null}

				{loadError || messageError ? (
					<div className="mt-5 rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
						<p className="m-0 text-body text-danger-deep">{loadError || messageError}</p>
						<button
							type="button"
							className="mt-3 inline-flex items-center rounded-md border border-danger-deep bg-white px-3 py-1.5 text-label font-medium text-danger-deep transition hover:bg-danger-surface"
							onClick={() => navigate('/proposals')}
						>
							Back to proposals
						</button>
					</div>
				) : null}

				{!isLoading && proposal !== null && proposal.status !== 'pending' && proposal.status !== 'approved' ? (
					<div className="mt-5 rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
						<p className="m-0 text-body font-medium text-danger-deep">
							This proposal is no longer open and cannot be signed.
						</p>
					</div>
				) : null}

				{!isLoading && !signResult && signerAlreadySigned ? (
					<div className="mt-5 rounded-xl border border-accent-border bg-highlight-surface px-4 py-3">
						<p className="m-0 text-body font-medium text-emphasis">
							You already signed this proposal. Additional signatures from the same signer are not allowed.
						</p>
					</div>
				) : null}

				{!isLoading && proposal !== null && (proposal.status === 'pending' || proposal.status === 'approved') && (
					<div className="mt-4 rounded-xl border border-accent-border bg-highlight-surface px-4 py-2.5">
						<PendingExpiryCountdown
							createdAtMs={proposal.createdAtUnixSeconds * 1000}
							expiresAtMs={proposal.expiresAtUnixSeconds * 1000}
						/>
					</div>
				)}

				{showQuorumPrompt && actionId !== undefined && (
					<div
						className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 px-4"
						onClick={(e) => {
							if (e.target === e.currentTarget) {
								setShowQuorumPrompt(false)
								navigate('/proposals')
							}
						}}
					>
						<div className="w-full max-w-120 rounded-2xl border border-[#e5e7eb] bg-white p-6 shadow-xl">
							<h2 className="m-0 font-display text-display-sm font-normal text-[#0a0a0a]">Quorum reached</h2>
							<p className="m-0 mt-2 text-body text-[#6b7280]">
								This proposal now has enough signatures. Do you want to broadcast the Bitcoin transaction now?
							</p>
							<div className="mt-5 flex gap-3">
								<button
									type="button"
									className="flex-1 rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black"
									onClick={() => navigate(`/proposals/${actionId}/broadcast`)}
								>
									Broadcast now
								</button>
								<button
									type="button"
									className="flex-1 rounded-xl border border-[#e5e7eb] bg-white px-4 py-2.5 text-body font-medium text-[#374151] transition hover:border-[#d1d5db] hover:bg-[#f9fafb]"
									onClick={() => {
										setShowQuorumPrompt(false)
										navigate('/proposals')
									}}
								>
									Later
								</button>
							</div>
						</div>
					</div>
				)}

				{!isLoading && proposal !== null && (canSign || signResult) && !messageError && loadError === null ? (
					<div className="mt-5">
						<SignProposalView
							authorityLabel={authorityLabel}
							proposalIdLabel={`#${proposal.seqNo}`}
							proposalTypeLabel={proposalTypeLabel}
							proposalTitle={proposalTitle}
							decodedAction={decodedAction}
							currentThreshold={currentThreshold}
							deviceDisplay={deviceDisplay}
							signingMessage={signingMessageSection(deviceDisplay, deviceMessage)}
							signResult={signResult}
							isSigning={isSigning || !sighashHex || !deviceMessage}
							error={signError}
							walletVendor={adapter.vendor}
							onSign={() => void handleSignWithHw()}
						/>
					</div>
				) : null}
			</div>
		</ScreenShell>
	)
}

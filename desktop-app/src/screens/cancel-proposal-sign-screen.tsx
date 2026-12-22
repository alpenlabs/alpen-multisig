import { useEffect, useState } from 'react'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { useAsm } from '@/hooks/use-asm'
import { asmAdmin } from '@/api/asm-admin'
import { computeSighash } from '@/api/signing'
import { assertWalletPubkeyBinding } from '@/domain/sign-proposal/wallet-binding'
import { deriveProposalActions } from '@/domain/proposal-detail/model/derive-proposal-actions'
import { EmbeddedTarget } from '@/domain/cancel-proposal/components/cancel-target-summary'
import { ShieldAccentIcon } from '@/assets/icons'
import { authorityDisplayName, authorityLabelForRole } from '@/lib/authority-label'
import { deviceCopy } from '@/lib/device-copy'
import { deviceSigningDisplay } from '@/lib/device-signing-display'
import { useSession } from '@/hooks/use-session'
import { useDeviceSigningMessage } from '@/hooks/use-device-signing-message'
import { SigningMessagePanel } from '@/components/signing-message-panel'
import { DeviceSigningHint } from '@/components/device-signing-hint'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import type { SignSighashResult } from '@/wallet/types'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'
export function CancelProposalSignScreen() {
	const navigate = useNavigate()
	const { actionId } = useParams<{ actionId: string }>()
	const { wallet, adapter, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const authorityLabel = authorityLabelForRole(selectedRole)
	const signerLabel = deviceCopy(adapter.vendor).label
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)

	const [isLoading, setIsLoading] = useState(true)
	const [loadError, setLoadError] = useState<string | null>(null)
	const [isSigning, setIsSigning] = useState(false)
	const [signError, setSignError] = useState<string | null>(null)
	const [signResult, setSignResult] = useState<SignSighashResult | null>(null)

	const { authority, signerPubkey, proposals, refresh, notice } = useAsm()
	const selected = proposals.find((bundle) => bundle.bundleId === actionId)
	const cancel = selected?.target ? selected : null
	const parentProposal = cancel ? cancel.targetProposal : selected
	const flow = cancel ? 'approve' : 'initiate'
	const [draft, setDraft] = useState<{ actionHex: string; seqNo: string } | null>(null)
	const [sighashHex, setSighashHex] = useState('')
	const cancelActionHex = cancel?.actionHex ?? draft?.actionHex ?? ''
	const cancelSeqNo = cancel?.seqNo ?? draft?.seqNo ?? ''
	const alreadySigned = cancel && deriveProposalActions(cancel, signerPubkey).alreadySigned
	const allowed =
		signerPubkey && (cancel ? deriveProposalActions(cancel, signerPubkey).canSign : parentProposal?.isCancelable)
	const {
		message: deviceMessage,
		messageHash: deviceMessageHash,
		error: messageError,
	} = useDeviceSigningMessage(
		cancelActionHex ? cancelSeqNo : null,
		cancelActionHex ? cancelActionHex.replace(/^0x/i, '') : null,
	)
	const deviceDisplay = deviceSigningDisplay(adapter.vendor, {
		message: deviceMessage,
		messageHash: deviceMessageHash,
	})

	const targetBundleId = cancel ? null : selected?.bundleId
	useEffect(() => {
		if (!targetBundleId) return
		let live = true
		void asmAdmin('asm_admin_prepare_cancel', { authority, bundleId: targetBundleId }).then((result) => {
			if (!live) return
			if (result.ok) setDraft(result.data)
			else {
				setLoadError(result.error)
				setIsLoading(false)
			}
		})
		return () => {
			live = false
		}
	}, [authority, targetBundleId])

	useEffect(() => {
		if (!cancelActionHex) return
		let live = true
		void computeSighash(cancelSeqNo, cancelActionHex).then((result) => {
			if (!live) return
			if (result.ok) setSighashHex(result.data.sighashHex)
			else setLoadError(result.error)
			setIsLoading(false)
		})
		return () => {
			live = false
		}
	}, [cancelActionHex, cancelSeqNo])

	async function handleBack() {
		await disconnectSession()
	}

	async function handleSign() {
		if (alreadySigned) {
			setSignError('You have already signed this cancel proposal.')
			return
		}
		if (!sighashHex) {
			setSignError('Sighash not ready. Reload the page.')
			return
		}
		if (!signerPubkey || !allowed || !actionId || !deviceMessage) return
		setIsSigning(true)
		setSignError(null)
		setSignResult(null)

		try {
			const signed = await adapter.signSighash(sighashHex, {
				seqno: cancelSeqNo,
				actionHex: cancelActionHex,
			})

			assertWalletPubkeyBinding(signerPubkey, signed.publicKeyHex)
			const signature = { authority, signerPubkey, signatureHex: signed.signatureHex }
			const result = cancel
				? await asmAdmin('asm_admin_sign', { ...signature, bundleId: cancel.bundleId })
				: await asmAdmin('asm_admin_cancel', {
						...signature,
						targetBundleId: actionId,
						seqNo: cancelSeqNo,
						actionHex: cancelActionHex,
					})
			if (!result.ok) throw new Error(result.error)
			setSignResult(signed)
			await refresh()
			navigate('/proposals/' + result.data + '/cancel')
		} catch (e) {
			setSignError(String(e))
			void refresh()
		} finally {
			setIsSigning(false)
		}
	}

	if (wallet === null) return <Navigate to="/" replace />
	if (!actionId) return <Navigate to="/proposals" replace />

	const flowTitle = flow === 'initiate' ? 'Initiate cancel' : 'Sign cancel'
	const flowSubtitle =
		flow === 'initiate'
			? `Sign with your ${signerLabel} to create the cancel proposal and add the first signature.`
			: `Sign with your ${signerLabel} to add your signature to the existing cancel proposal.`

	const buttonLabel = isSigning
		? 'Signing…'
		: flow === 'initiate'
			? 'Sign to initiate cancel'
			: 'Sign to approve cancel'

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
					{flowTitle}
				</h1>
				<p className="m-0 mt-1 text-body-sm text-[#6b7280]">{flowSubtitle}</p>

				{isLoading && (
					<div className="mt-5 rounded-xl border border-[#e5e7eb] bg-white px-4 py-3 text-body text-[#6b7280]">
						Loading…
					</div>
				)}

				{(loadError || messageError) && (
					<div className="mt-5 rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
						<p className="m-0 text-body text-danger-deep">{loadError || messageError}</p>
						<button
							type="button"
							className="mt-3 inline-flex items-center rounded-md border border-danger-deep bg-white px-3 py-1.5 text-label font-medium text-danger-deep transition hover:bg-danger-surface"
							onClick={() => navigate(`/proposals/${actionId}/cancel`)}
						>
							Back to cancel
						</button>
					</div>
				)}

				{!isLoading && alreadySigned && (
					<div className="mt-5 rounded-xl border border-accent-border bg-highlight-surface px-4 py-3">
						<p className="m-0 text-body font-medium text-emphasis">You have already signed this cancel proposal.</p>
					</div>
				)}

				{!isLoading && selected && !loadError && !messageError && (
					<div className="mt-5 space-y-4">
						{/* Target proposal context */}
						<div className="rounded-xl border border-[#e5e7eb] bg-white px-6 py-5 shadow-sm">
							<p className="m-0 text-mono-sm font-semibold uppercase tracking-wider text-[#9ca3af]">Target proposal</p>
							<p className="m-0 mt-1 text-body-sm font-medium text-[#111827]">
								{parentProposal ? 'Proposal #' + parentProposal.seqNo : 'Queue update ID ' + cancel?.target?.updateId} ·{' '}
								{authorityDisplayName(selected.authority)}
							</p>
							<p className="m-0 mt-0.5 text-label text-[#6b7280]">
								This cancel action will remove the queued update from the activation queue.
							</p>
						</div>

						{!parentProposal && cancel?.target && <EmbeddedTarget {...cancel.target} />}
						{/* What the device will render for this signature. Shown only while there is something
						    to sign, and next to the button, because the comparison happens with the device
						    already prompting. The hint carries its own card, so it needs no wrapper. */}
						{deviceDisplay.kind === 'none' && deviceMessage && (
							<SigningMessagePanel
								message={deviceMessage}
								placeholder=""
								error={null}
								testId="e2e-cancel-signing-message"
								labelId="cancel-signing-message"
							/>
						)}
						{!alreadySigned && !signResult && <DeviceSigningHint display={deviceDisplay} />}

						{/* Sign error */}
						{signError && (
							<div className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
								<p className="m-0 text-body text-danger-deep">{signError}</p>
							</div>
						)}

						{/* Sign success */}
						{signResult && (
							<div className="rounded-xl border border-[#d1fae5] bg-[#f0fdf4] px-4 py-3">
								<p className="m-0 text-body font-medium text-[#065f46]">Signed successfully.</p>
							</div>
						)}

						{/* Sign button */}
						{!alreadySigned && !signResult && (
							<button
								type="button"
								disabled={isSigning || !sighashHex || !allowed || !deviceMessage}
								className="w-full rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black disabled:cursor-not-allowed disabled:opacity-50"
								onClick={() => void handleSign()}
							>
								{buttonLabel}
							</button>
						)}
					</div>
				)}
			</div>
		</ScreenShell>
	)
}

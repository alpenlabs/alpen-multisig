import { useState, useEffect } from 'react'
import type { ReactNode } from 'react'
import type { AsmRaisePreview, AsmSendPreview, AsmBundle } from '@/types/asm-admin'
import type { AdminWalletError } from '@/api/admin-wallet'
import { WalletIcon } from '@/assets/icons'
import { CopyButton } from '@/components/copy-button'
import { SectionLabel } from '@/components/section-label'
import { isBroadcastConfirmDisabled, satsToBtc } from '../model/broadcast-proposal'
import type { AdminWalletInfoView } from '../hooks/use-admin-wallet-info'
import { BroadcastDevicePrompt } from './broadcast-device-prompt'
import { authorityDisplayName } from '@/lib/authority-label'
import { deviceCopy } from '@/lib/device-copy'
import type { WalletVendor } from '@/wallet/types'

type Props = {
	bundle: AsmSendPreview | AsmRaisePreview
	feeRateSatPerKvb: number | null
	proposal: AsmBundle | null
	onBroadcast: () => void
	isBroadcasting: boolean

	/** Cancel flow only — `false` means the targeted action already left the ASM queue. */
	targetQueued?: boolean | null
	// ── Admin Wallet, required on purpose ─────────────────────────────────────
	// The Admin Wallet always funds the commit, so a screen that renders this card must wire it.
	// These were optional once, and the cancel screen silently omitted them: the send button read
	// `adminWalletInfo == null` and stayed disabled forever (issue #484). Required keys turn that
	// class of mistake into a compile error. Use `useBroadcastAdminWallet(adapter.vendor)` and spread its
	// `cardProps`. Values may still be null/undefined — only the wiring is mandatory.
	canSign: boolean
	canSignReason: string | undefined
	/** `null` = loading, `undefined` = unavailable. */
	adminWalletInfo: AdminWalletInfoView | null | undefined
	lastSyncedAt: string | null | undefined
	syncError: AdminWalletError | null | undefined
	/** Signer connected in this session — drives the device-specific broadcast prompt. */
	walletVendor: WalletVendor
	/** Fee selection UI (presets + custom input), rendered above the fee breakdown. */
	feeSelector: ReactNode
}

/** bech32 human-readable part — everything before the separator (`bcrt`, `tb`, `bc`). */
function hrpOf(address: string): string {
	const separator = address.lastIndexOf('1')
	return separator === -1 ? '' : address.slice(0, separator)
}

const TIME_UNITS = [
	{ label: 'h', seconds: 3600 },
	{ label: 'm', seconds: 60 },
	{ label: 's', seconds: 1 },
] as const

function relativeTime(isoStr: string): string {
	const ts = isNaN(Number(isoStr)) ? Date.parse(isoStr) : Number(isoStr) * 1000
	const diffSeconds = Math.floor((Date.now() - ts) / 1000)

	for (const unit of TIME_UNITS) {
		const value = Math.floor(diffSeconds / unit.seconds)
		if (value >= 1 || unit.label === 's') {
			return `${value}${unit.label} ago`
		}
	}
	return '0s ago'
}

function LastSyncLabel({ lastSyncedAt }: { lastSyncedAt: string }) {
	const [, setTick] = useState(0)

	useEffect(() => {
		const interval = setInterval(() => setTick((t) => t + 1), 15000)
		return () => clearInterval(interval)
	}, [])

	return <span className="text-label text-[#9ca3af]">Last sync: {relativeTime(lastSyncedAt)}</span>
}

export function BroadcastDetailsCard({
	feeRateSatPerKvb,
	bundle,
	proposal,
	onBroadcast,
	isBroadcasting,
	canSign,
	canSignReason,
	targetQueued,
	adminWalletInfo,
	lastSyncedAt,
	syncError,

	feeSelector,
	walletVendor,
}: Props) {
	const raising = 'revealTxid' in bundle
	const previewCurrent = bundle.feeRateSatPerKvb === feeRateSatPerKvb
	const collectedSignatures = proposal?.signedBy.length ?? 0
	const requiredSignatures = proposal?.threshold ?? 0
	// The commit preview is rendered the way the connected device will show it, which off
	// mainnet is a different prefix from the network's own (issue #401). The wallet's funding
	// address is the network's, so a differing HRP is exactly that case.
	const showsForeignPrefix =
		!raising && adminWalletInfo != null && hrpOf(bundle.commitAddress) !== hrpOf(adminWalletInfo.address)

	const signaturesProgress =
		requiredSignatures === 0 ? 100 : Math.min((collectedSignatures / requiredSignatures) * 100, 100)

	return (
		<div className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm">
			{isBroadcasting && deviceCopy(walletVendor).isHardware && (
				<div className="border-b border-[#f3f4f6] p-6">
					<BroadcastDevicePrompt walletVendor={walletVendor} raising={raising} />
				</div>
			)}
			{proposal && (
				<div className="border-b border-[#f3f4f6] p-6 pb-5">
					<div className="flex items-start justify-between gap-3">
						<div className="min-w-0 flex-1">
							<h2 className="m-0 font-display text-[26px] leading-[1.2] text-[#0a0a0a]">Proposal #{proposal.seqNo}</h2>
							<p className="m-0 mt-1 text-body-sm text-[#6b7280]">{authorityDisplayName(proposal.authority)}</p>
						</div>
						<span className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-[#a7f3d0] bg-[#ecfdf5] px-2.5 py-0.75 text-mono-sm font-medium whitespace-nowrap text-[#059669]">
							<span className="h-1.5 w-1.5 flex-none rounded-full bg-[#059669]" aria-hidden="true" />
							Quorum reached
						</span>
					</div>

					<div className="mt-4">
						<div className="mb-1.5 flex items-center justify-between gap-3">
							<p className="m-0 text-body-sm font-medium text-[#121212]">Signatures</p>
							<p className="m-0 text-body-sm font-medium text-[#121212]">
								{collectedSignatures} / {requiredSignatures} <span className="font-normal text-[#6b7280]">signed</span>
							</p>
						</div>
						<div className="h-1.5 rounded-full bg-[#ebedf0]">
							<div
								className="h-1.5 rounded-full transition-all"
								style={{ width: `${signaturesProgress}%`, background: '#0f9d7a' }}
							/>
						</div>
					</div>
				</div>
			)}

			<div className="space-y-5 p-6">
				{raising ? (
					<div>
						<SectionLabel>Reveal TXID</SectionLabel>
						<p className="break-all font-mono text-label text-[#374151]">{bundle.revealTxid}</p>
						{previewCurrent && (
							<p className="mt-2 text-body-sm text-[#6b7280]">
								{bundle.commitMined
									? 'The rate covers the reveal and the new fee transaction.'
									: 'The rate covers the commit, reveal and new fee transaction.'}
							</p>
						)}
					</div>
				) : (
					<div>
						<SectionLabel>Commit address</SectionLabel>
						<div className="flex items-start gap-2 rounded-lg border border-[#e5e7eb] bg-[#f9fafb] px-3 py-2.5">
							<span className="min-w-0 flex-1 break-all font-mono text-label leading-relaxed text-[#111827]">
								{bundle.commitAddress}
							</span>
						</div>
						{deviceCopy(walletVendor).isHardware && showsForeignPrefix && (
							<p className="mt-2 text-mono-sm leading-[1.45] text-[#9ca3af]">
								Shown with the prefix your {deviceCopy(walletVendor).label} renders — its firmware has no coin for this
								network. Compare it with the device screen character for character; the transaction itself pays the
								address for this network, with the same characters after the prefix.
							</p>
						)}
						<p className="mt-2 text-body-sm text-[#6b7280]">
							{previewCurrent ? (
								<>
									{satsToBtc(bundle.commitAmountSats)} BTC{' '}
									<span className="text-label text-[#9ca3af]">({bundle.commitAmountSats.toLocaleString()} sats)</span>
								</>
							) : (
								'Updating…'
							)}
						</p>
					</div>
				)}

				<fieldset disabled={isBroadcasting} className="min-w-0">
					<SectionLabel>Network fee</SectionLabel>
					{feeSelector}
				</fieldset>

				{adminWalletInfo !== undefined && (
					<div>
						<SectionLabel>Funding Source</SectionLabel>
						{adminWalletInfo == null ? (
							<div className="animate-pulse space-y-px overflow-hidden rounded-lg border border-[#f3f4f6]">
								<div className="h-13 bg-[#f3f4f6]" />
								<div className="h-10 bg-[#f9fafb]" />
							</div>
						) : (
							<div className="overflow-hidden rounded-lg border border-[#e5e7eb]">
								<div className="flex items-center justify-between gap-3 bg-[#f9fafb] px-3 py-2.5">
									<span className="flex min-w-0 items-center gap-2.5">
										<span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-accent-border bg-bg-surface">
											<WalletIcon width={16} height={16} className="text-accent" />
										</span>
										<span className="flex min-w-0 flex-col">
											<span className="text-body-sm font-medium text-[#111827]">Admin wallet</span>
											<span className="text-mono-sm text-[#9ca3af]">
												{raising
													? bundle.addsCoins
														? 'Adds confirmed funds from the Admin Wallet'
														: 'Uses funds from this send'
													: 'Pays the network fee'}
											</span>
										</span>
									</span>
									<span className="flex shrink-0 flex-col items-end">
										<span
											className={`text-body-sm font-semibold ${
												!raising && adminWalletInfo.balanceSats === 0 ? 'text-danger' : 'text-[#111827]'
											}`}
										>
											{adminWalletInfo.balanceSats.toLocaleString()} sats
										</span>
										<span className="text-mono-sm text-[#9ca3af]">
											{satsToBtc(adminWalletInfo.balanceSats)} BTC available
										</span>
									</span>
								</div>
								<div className="flex items-start gap-2 border-t border-[#eef0f2] bg-white px-3 py-2.5">
									<span
										data-testid="e2e-admin-wallet-funding-address"
										className="min-w-0 flex-1 break-all font-mono text-label leading-relaxed text-[#6b7280]"
									>
										{adminWalletInfo.address}
									</span>
									<CopyButton text={adminWalletInfo.address} />
								</div>
								{syncError != null ? (
									<div className="border-t border-[#eef0f2] bg-white px-3 py-1.5">
										<span className="text-label text-danger">
											Sync error: {'message' in syncError ? syncError.message : syncError.type}
										</span>
									</div>
								) : lastSyncedAt != null ? (
									<div className="border-t border-[#eef0f2] bg-white px-3 py-1.5">
										<LastSyncLabel lastSyncedAt={lastSyncedAt} />
									</div>
								) : null}
							</div>
						)}
					</div>
				)}

				<button
					type="button"
					data-testid="e2e-broadcast-confirm"
					disabled={isBroadcastConfirmDisabled({
						previewCurrent,
						raising,
						isBroadcasting,
						canSign,
						targetQueued,
						adminWalletInfo,
					})}
					onClick={onBroadcast}
					className="w-full rounded-xl border border-[#111827] bg-[#111827] px-4 py-2.5 text-body font-medium text-white transition hover:bg-black disabled:cursor-not-allowed disabled:opacity-60"
				>
					{isBroadcasting && deviceCopy(walletVendor).isHardware
						? 'Approve on device…'
						: isBroadcasting
							? 'Sending…'
							: raising
								? 'Raise fee'
								: 'Send'}
				</button>
				{targetQueued === false && (
					<p className="mt-2 text-center text-label text-danger-strong">
						The action targeted by this cancel is no longer queued on the ASM (it was already enacted or removed) — this
						cancel can no longer be sent.
					</p>
				)}
				{!canSign && (
					<p className="mt-2 text-center text-label text-[#6b7280]">
						{canSignReason ?? 'Hardware wallet required to sign'}
					</p>
				)}
				{!raising && canSign && adminWalletInfo != null && adminWalletInfo.balanceSats === 0 && (
					<p className="mt-2 text-center text-label text-[#6b7280]">
						Insufficient balance — fund the admin wallet to broadcast
					</p>
				)}
			</div>
		</div>
	)
}

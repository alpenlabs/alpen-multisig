import { CopyButton } from '@/components/copy-button'
import type { UnconfirmedTxView } from '@/domain/admin-wallet/model/view-models'
import { relativeTime } from '@/domain/admin-wallet/model/relative-time'

export type UnconfirmedTxRowProps = {
	row: UnconfirmedTxView
	isWatchOnly: boolean
	isBumpOpen: boolean
	onToggleBump(): void
}

function ReplacementStatus({ row }: { row: UnconfirmedTxView }) {
	if (!row.canBump) {
		return (
			<span className="flex-none rounded-full bg-[#f3f4f6] px-1.5 py-0.5 font-sans text-[10px] font-medium uppercase tracking-[0.04em] text-[#6b7280]">
				Not replaceable
			</span>
		)
	}
	return (
		<span className="flex-none rounded-full bg-[#ecfdf5] px-1.5 py-0.5 font-sans text-[10px] font-medium uppercase tracking-[0.04em] text-[#047857]">
			RBF
		</span>
	)
}

export function UnconfirmedTxRow({ row, isWatchOnly, isBumpOpen, onToggleBump }: UnconfirmedTxRowProps) {
	const lastSeenLabel = row.lastSeenIso !== null ? relativeTime(row.lastSeenIso, new Date()) : null
	const feeSummary = `Fee ${row.feeLabel} · ${row.feeRateLabel}${lastSeenLabel !== null ? ` · ${lastSeenLabel}` : ''}`

	return (
		<div className="py-2.5" data-testid={`e2e-wallet-tx-row-${row.txid}`}>
			<div className="flex items-center justify-between gap-2">
				<span className="flex min-w-0 items-center gap-1.5 font-mono text-label text-[#111827]" title={row.txid}>
					<span className="min-w-0 truncate">{row.shortTxid}</span>
					<CopyButton text={row.txid} variant="icon" />
				</span>
				<span className="flex-none font-mono text-label tabular-nums text-[#111827]">{row.netLabel}</span>
			</div>
			<div className="mt-1 flex items-center justify-between gap-2">
				<span className="flex min-w-0 items-center gap-1.5 text-mono-sm text-[#6b7280]">
					<ReplacementStatus row={row} />
					<span className="truncate" title={feeSummary}>
						{feeSummary}
					</span>
				</span>
				{row.canBump && (
					<button
						type="button"
						onClick={onToggleBump}
						disabled={isWatchOnly}
						title={isWatchOnly ? 'Hardware wallet required to sign' : undefined}
						aria-expanded={isBumpOpen}
						data-testid={`e2e-wallet-tx-bump-${row.txid}`}
						className={`flex-none rounded-lg border px-2.5 py-1 text-mono-sm font-medium transition ${
							isWatchOnly
								? 'cursor-not-allowed border-[#f3f4f6] text-[#d1d5db]'
								: isBumpOpen
									? 'border-[#111827] bg-[#111827] text-white'
									: 'border-[#e5e7eb] text-[#374151] hover:border-[#111827] hover:text-[#111827]'
						}`}
					>
						{isBumpOpen ? 'Close' : 'Bump fee'}
					</button>
				)}
			</div>
		</div>
	)
}

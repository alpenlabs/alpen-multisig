import type { TransactionSigningProps } from '../hooks/use-transaction-review'
import { useState } from 'react'
import { Button } from '@/components/button'
import { CopyButton } from '@/components/copy-button'
import { Paginator } from '@/components/paginator'
import type { PendingBundle } from '../model/payout-admin.types'
import { PENDING_COLUMNS, PendingTransactionRow } from './pending-transaction-row'
import { formatTimeRemaining, truncate } from '../model/payout-mapping'
import { Alert } from './payout-ui'

type Props = {
	bundles: PendingBundle[]
	hasConflicts: boolean
	signingProps: TransactionSigningProps
	onPasteSignatures: (bundleId: string, txId: string) => void
	onCopySignatures: (bundleId: string, txId: string) => void
	onExportTransaction: (bundleId: string, txId: string) => void
	onRebroadcast: (bundleId: string, txId: string) => void
	onExportBundle: (bundleId: string) => void
}

const PAGE_SIZE = 10

/** Pending transactions inside their bundles. Each bundle expires as a whole. */
export function PendingTransactionsList({
	bundles,
	hasConflicts,
	signingProps,
	onPasteSignatures,
	onCopySignatures,
	onExportTransaction,
	onRebroadcast,
	onExportBundle,
}: Props) {
	const [page, setPage] = useState(1)
	const [open, setOpen] = useState<string | null>(null)
	const totalPages = Math.ceil(bundles.length / PAGE_SIZE)
	const currentPage = Math.min(page, totalPages)
	const paged = bundles.slice((currentPage - 1) * PAGE_SIZE, currentPage * PAGE_SIZE)

	if (bundles.length === 0) {
		return (
			<div className="rounded-xl border border-[#e5e7eb] bg-white px-6 py-12 text-center">
				<div className="mx-auto mb-3 flex h-10 w-10 items-center justify-center rounded-full border border-[#e5e7eb] bg-bg-base text-[#9ca3af]">
					<svg width={18} height={18} viewBox="0 0 24 24" fill="none" aria-hidden>
						<circle cx="12" cy="12" r="9" stroke="currentColor" strokeWidth="1.5" />
						<path d="M12 7v5l3 3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
					</svg>
				</div>
				<p className="m-0 font-display text-heading text-[#0a0a0a]">No pending transactions</p>
				<p className="m-0 mt-1.5 text-body-sm text-[#6b7280]">
					Create a block payouts transaction or import a bundle to start collecting signatures.
				</p>
			</div>
		)
	}

	return (
		<div className="flex flex-col gap-3">
			{hasConflicts && (
				<Alert kind="warning">
					Some pending transactions share an input (marked ⚠). Only one of them can confirm. Open Details to see which
					input.
				</Alert>
			)}
			{paged.map((bundle) => {
				const { label: timeLabel, urgent } = formatTimeRemaining(bundle.expiresAt)

				return (
					<div key={bundle.id} className="rounded-xl border border-[#e5e7eb] bg-white">
						<div className="flex items-center justify-between gap-3 border-b border-[#e5e7eb] px-5 py-2.5 text-body-sm text-[#0a0a0a]">
							<span className="flex min-w-0 items-center gap-1">
								<span className="font-semibold">Bundle</span>
								<span title={bundle.id} className="truncate font-mono">
									{truncate(bundle.id, 12, 6)}
								</span>
								<CopyButton text={bundle.id} variant="icon" />
							</span>
							<span className="flex shrink-0 items-center gap-3">
								<span
									className={urgent ? 'font-semibold text-emphasis' : 'text-[#6b7280]'}
									title={bundle.expiresAt?.toLocaleString()}
								>
									{timeLabel === 'Expired' ? 'Expired' : `${timeLabel} left`}
								</span>
								<Button size="sm" variant="secondary" onClick={() => onExportBundle(bundle.id)}>
									Export bundle
								</Button>
							</span>
						</div>
						<div
							className={`${PENDING_COLUMNS} border-b border-[#e5e7eb] px-5 py-2 text-mono-sm font-semibold uppercase tracking-wider text-[#9ca3af]`}
						>
							<span>Status</span>
							<span>Transaction ID</span>
							<span>Inputs</span>
							<span>Signatures</span>
							<span />
						</div>
						{bundle.txs.map((tx) => (
							<PendingTransactionRow
								key={tx.id}
								tx={tx}
								bundleId={bundle.id}
								open={open === `${bundle.id}:${tx.id}`}
								onToggle={() => setOpen(open === `${bundle.id}:${tx.id}` ? null : `${bundle.id}:${tx.id}`)}
								signingProps={signingProps}
								onPasteSignatures={() => onPasteSignatures(bundle.id, tx.id)}
								onCopySignatures={() => onCopySignatures(bundle.id, tx.id)}
								onExportTransaction={() => onExportTransaction(bundle.id, tx.id)}
								onRebroadcast={() => onRebroadcast(bundle.id, tx.id)}
							/>
						))}
					</div>
				)
			})}
			<Paginator page={currentPage} totalPages={totalPages} onPageChange={setPage} />
		</div>
	)
}

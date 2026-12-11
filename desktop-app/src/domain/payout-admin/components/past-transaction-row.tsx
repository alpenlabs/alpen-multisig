import type { PastBlockPayoutsTx } from '../model/payout-admin.types'

export const PAST_COLUMNS = 'grid grid-cols-[minmax(0,1fr)_7rem_10rem] items-center gap-x-4'

type Props = {
	tx: PastBlockPayoutsTx
}

function truncate(str: string, head = 10, tail = 8): string {
	if (str.length <= head + tail + 3) return str
	return `${str.slice(0, head)}…${str.slice(-tail)}`
}

function formatDate(d: Date): string {
	return d.toLocaleString(undefined, {
		year: 'numeric',
		month: 'short',
		day: 'numeric',
		hour: '2-digit',
		minute: '2-digit',
	})
}

/** A confirmed block payouts transaction. Past transactions have no buttons. */
export function PastTransactionRow({ tx }: Props) {
	return (
		<div className="border-t border-[#f3f4f6] first:border-t-0">
			<div className={`${PAST_COLUMNS} px-5 py-2.5 text-body-sm`}>
				{/* TX ID */}
				<span title={tx.id} className="block truncate font-mono text-body-sm font-medium text-[#0a0a0a]">
					{truncate(tx.id, 12, 6)}
				</span>

				{/* Status badge */}
				<span
					className="inline-flex justify-self-start items-center gap-1.5 rounded-md border px-2 py-0.5 text-mono-sm font-medium"
					style={{ background: '#ecfdf5', color: '#059669', borderColor: '#a7f3d0' }}
				>
					<span className="h-1.5 w-1.5 flex-none rounded-full" style={{ background: '#059669' }} aria-hidden="true" />
					Confirmed
				</span>

				{/* Timestamp */}
				<span className="text-label text-[#6b7280]">{tx.blockTimestamp ? formatDate(tx.blockTimestamp) : ''}</span>
			</div>
		</div>
	)
}

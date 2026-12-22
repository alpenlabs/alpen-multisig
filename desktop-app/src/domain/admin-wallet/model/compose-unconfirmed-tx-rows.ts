import type { UnconfirmedTxDto } from '@/api/admin-wallet'
import { formatSatPerVb } from '@/domain/fee-selection/model/fee-rate'
import { formatSignedSats } from './format-signed-sats'
import { truncTxid } from './trunc-txid'

export type UnconfirmedTxView = {
	txid: string
	shortTxid: string
	/** Signed net amount, e.g. "−40,141 sats". */
	netLabel: string
	feeLabel: string
	feeRateLabel: string
	/** ISO timestamp for relativeTime(); null when the indexer gave no last-seen. */
	lastSeenIso: string | null
	canBump: boolean
	currentFeeRateSatPerKvb: number | null
	vsizeVbytes: number
}

/** Maps unconfirmed-tx DTOs to display rows. Order is preserved (backend sorts newest-first). */
export function composeUnconfirmedTxRows(txs: UnconfirmedTxDto[]): UnconfirmedTxView[] {
	return txs.map((tx) => {
		return {
			txid: tx.txid,
			shortTxid: truncTxid(tx.txid),
			netLabel: formatSignedSats(tx.netSats),
			feeLabel: tx.feeSats !== null ? `${tx.feeSats.toLocaleString()} sats` : 'Unknown',
			feeRateLabel: tx.feeRateSatPerKvb !== null ? `${formatSatPerVb(tx.feeRateSatPerKvb)} sat/vB` : '—',
			lastSeenIso: tx.lastSeenSecs !== null ? new Date(tx.lastSeenSecs * 1000).toISOString() : null,
			canBump: tx.isRbfSignaling,
			currentFeeRateSatPerKvb: tx.feeRateSatPerKvb,
			vsizeVbytes: tx.vsizeVbytes,
		}
	})
}

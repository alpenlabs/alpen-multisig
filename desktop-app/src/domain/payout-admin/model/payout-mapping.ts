import type * as api from '@/api/payout-admin'
import type { PendingBlockPayoutsTx, PendingBundle } from './payout-admin.types'

/**
 * Whether this admin can sign the transaction: it is not broadcast or fully signed yet, and this admin's claim
 * signatures or fee input signatures are missing. Pasted claim signatures do not sign this admin's fee inputs.
 */
export function canSign(tx: PendingBlockPayoutsTx): boolean {
	return tx.broadcast === null && !tx.fullySigned && (!tx.signedByCurrentUser || tx.needsFeeSignature)
}

/** "Unverified" while no claim input is covered, "21/25 Verified" while some are, "Verified" once the transaction is. */
export function verificationLabel(tx: PendingBlockPayoutsTx): string {
	if (tx.verified) return 'Verified'

	const verifiedInputs = tx.inputs.filter((input) => input.verified).length

	if (verifiedInputs === 0) return 'Unverified'

	return `${verifiedInputs}/${tx.inputs.length} Verified`
}

export function mapBundles(overview: api.PayoutOverview, key: string): PendingBundle[] {
	const sharedClaims = new Set(
		overview.sharedInputs.filter((shared) => shared.kind === 'claim').map((shared) => shared.outpoint),
	)
	const sharing = new Set(overview.sharedInputs.flatMap((shared) => shared.txids))

	return overview.bundles.map((bundle) => ({
		id: bundle.bundleId,
		expiresAt: bundle.expiresAtUnixSeconds === null ? null : new Date(bundle.expiresAtUnixSeconds * 1000),
		txs: bundle.pending.map((tx) => ({
			id: tx.txid,
			verified: tx.verified,
			inputs: tx.claimInputs.map(({ outpoint, verified }) => ({
				outpoint,
				verified,
				isConflicting: sharedClaims.has(outpoint),
			})),
			claimInputCount: tx.claimInputCount,
			adminsSigned: tx.adminsSigned,
			signaturesRequired: tx.signaturesNeeded,
			signedByCurrentUser: tx.signedBy.includes(key),
			needsFeeSignature: tx.unsignedOwnFeeInputs,
			fullySigned: tx.fullySigned,
			sharesInput: sharing.has(tx.txid),
			broadcast: tx.broadcast,
		})),
	}))
}

export function feeRateTenths(raw: string): number | null {
	if (!/^\d+(\.\d)?$/.test(raw)) return null

	const value = Math.round(Number(raw) * 10)

	return value >= 1 && value <= 100000 ? value : null
}

export function formatTimeRemaining(expiresAt: Date | null): { label: string; urgent: boolean } {
	if (expiresAt === null) return { label: '—', urgent: false }
	const ms = expiresAt.getTime() - Date.now()
	if (ms <= 0) return { label: 'Expired', urgent: true }
	const totalMinutes = Math.floor(ms / 60000)
	const hours = Math.floor(totalMinutes / 60)
	const minutes = totalMinutes % 60
	const urgent = hours < 24
	if (hours >= 24) {
		const days = Math.floor(hours / 24)
		const remHours = hours % 24
		return { label: `${days}d ${remHours}h`, urgent: false }
	}
	return { label: `${hours}h ${minutes}m`, urgent }
}

export function truncate(str: string, head = 10, tail = 8): string {
	if (str.length <= head + tail + 3) return str
	return `${str.slice(0, head)}…${str.slice(-tail)}`
}

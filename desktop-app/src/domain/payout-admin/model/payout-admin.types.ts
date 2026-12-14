import type { PayoutReports } from '@/api/payout-admin'

export type BlockPayoutsInput = { outpoint: string; verified: boolean; isConflicting: boolean }

export type PendingBlockPayoutsTx = {
	id: string
	verified: boolean
	inputs: BlockPayoutsInput[]
	claimInputCount: number
	adminsSigned: number
	signaturesRequired: number
	signedByCurrentUser: boolean
	// True while a fee input of this admin's Admin Wallet still lacks this admin's signature.
	needsFeeSignature: boolean
	fullySigned: boolean
	// True when an input of this transaction is also spent by another pending transaction.
	sharesInput: boolean
	// Null until this app broadcast the transaction; then the error of the last attempt, if any.
	broadcast: { error: string | null } | null
}

export type PendingBundle = {
	id: string
	expiresAt: Date | null
	txs: PendingBlockPayoutsTx[]
}

export type PastBlockPayoutsTx = {
	id: string
	blockTimestamp?: Date
}

// 'create' replaces the lists with the Block payouts page, filled with leftover claims after a verification;
// the other two are dialogs.
export type ActiveModal =
	| { kind: 'paste'; bundleId: string; txId: string }
	| { kind: 'verify' }
	| { kind: 'create'; initial?: { text: string; reports: PayoutReports } }
	| null

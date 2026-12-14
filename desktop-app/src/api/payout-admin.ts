/** Binding Tauri command contract (camelCase arguments and responses):
 * payout_admin_identity, payout_admin_show_key, payout_admin_load_deployment,
 * payout_admin_sign_in_review, payout_admin_sign_in, payout_admin_sign_out, payout_admin_overview,
 * payout_admin_verify_pending_reports, payout_admin_review_pending, payout_admin_sign_pending,
 * payout_admin_copy_signatures, payout_admin_paste_signatures, payout_admin_import_bundle,
 * payout_admin_export_bundle, payout_admin_export_transaction, payout_admin_rebroadcast,
 * payout_admin_verify_reports, payout_admin_bundle, payout_admin_review_transaction,
 * payout_admin_confirm_transaction, payout_admin_finish_block_payouts.
 * Review calls never touch the device. Sign/confirm consumes a reviewId tied to
 * the exact reviewed payload; stale reviews must be rejected by Rust. Sessions,
 * bundles and verified claims stay in Rust; times are epoch seconds, amounts sats,
 * fee rates integer tenths of sat/vB (1..100000), outpoints "txid:vout".
 */
import { z } from 'zod'
import { tauriCall } from '@/api/tauri-bridge'
import type { ApiResult } from '@/types'

const count = z.number().int().nonnegative()
const identitySchema = z.object({
	adminKey: z.string(),
	expectedAddress: z.string(),
	accountXpub: z.string(),
	fingerprint: z.string(),
})

export type PayoutIdentity = z.infer<typeof identitySchema>

const deploymentSchema = z.object({
	network: z.string(),
	threshold: count,
	adminKeys: z.array(z.string()),
	warnings: z.array(z.string()),
})

export type PayoutDeployment = z.infer<typeof deploymentSchema>

const pendingSchema = z.object({
	txid: z.string(),
	// Each claim input, and whether false-claim reports checked by this app cover it.
	claimInputs: z.array(z.object({ outpoint: z.string(), verified: z.boolean() })),
	claimInputCount: count,
	adminsSigned: count,
	signaturesNeeded: count,
	signedBy: z.array(z.string()),
	verified: z.boolean(),
	fullySigned: z.boolean(),
	// True while a fee input of this admin's Admin Wallet still lacks this admin's signature.
	unsignedOwnFeeInputs: z.boolean(),
	// Null until this app broadcast the transaction; then the error of the last attempt, if any.
	broadcast: z.object({ error: z.string().nullable() }).nullable(),
})

export type PendingPayout = z.infer<typeof pendingSchema>

const pendingBundleSchema = z.object({
	bundleId: z.string(),
	createdAtUnixSeconds: z.number().int().nullable(),
	expiresAtUnixSeconds: z.number().int().nullable(),
	pending: z.array(pendingSchema),
})

const pastSchema = z.object({
	txid: z.string(),
	blockTimeUnixSeconds: z.number().int().nullable(),
})

export type PastPayout = z.infer<typeof pastSchema>

const overviewSchema = z.object({
	hidden: count,
	bundles: z.array(pendingBundleSchema),
	past: z.array(pastSchema),
	sharedInputs: z.array(
		z.object({ outpoint: z.string(), kind: z.enum(['claim', 'feeCoin']), txids: z.array(z.string()) }),
	),
	// Why the last sync with the coordinator failed; it is tried again on the next refresh.
	syncError: z.string().nullable(),
	refused: z.array(z.string()),
})

export type PayoutOverview = z.infer<typeof overviewSchema>

const signInReviewSchema = z.object({
	reviewId: z.string(),
	coordinatorUrl: z.string(),
	adminKey: z.string(),
	nonce: z.string(),
	expiresAtUnixSeconds: z.number().int(),
	deviceScreens: z.array(z.string()),
})

export type PayoutSignInReview = z.infer<typeof signInReviewSchema>

const sessionSchema = z.object({ adminKey: z.string(), expiresAtUnixSeconds: z.number().int() })

export type PayoutSession = z.infer<typeof sessionSchema>

const claimSchema = z.object({ outpoint: z.string() })

export type PayoutClaim = z.infer<typeof claimSchema>

const transactionSchema = z.object({
	transactionId: z.string(),
	claims: z.array(claimSchema),
	claimInputCount: count,
	feeSat: count,
	vsize: count,
	changeSat: count,
	errors: z.array(z.string()),
})

export type BundledPayout = z.infer<typeof transactionSchema>

const reviewSchema = z.object({
	reviewId: z.string(),
	blockPayoutsTxid: z.string(),
	claims: z.array(claimSchema),
	claimInputCount: count,
	feeSat: count,
	vsize: count,
	changeAddress: z.string(),
	changeSat: count,
	deviceScreens: z.array(z.string()),
	// True starting at 15 claim inputs; Ledger PIN lock can interrupt loading.
	pinLockWarning: z.boolean(),
	warnings: z.array(z.string()),
})

export type PayoutReview = z.infer<typeof reviewSchema>

const pasteSchema = z.object({
	added: count,
	alreadyPresent: count,
	invalid: z.array(z.object({ raw: z.string(), reason: z.string() })),
})

export type PayoutPasteResult = z.infer<typeof pasteSchema>

const broadcastSchema = z.object({ txid: z.string(), broadcastError: z.string().nullable() })

export type PayoutBroadcastResult = z.infer<typeof broadcastSchema>

const reportsSchema = z.object({
	verificationId: z.string(),
	reports: z.array(
		z.object({
			newClaimAdminPayoutOutpoint: z.string().nullable(),
			report: z.object({ contestTxids: z.array(z.string()) }),
			verdict: z.enum(['valid', 'invalid', 'spent']),
			reasons: z.array(z.string()),
		}),
	),
	malformed: z.array(z.object({ position: count, error: z.string() })),
})

export type PayoutReports = z.infer<typeof reportsSchema>

const pendingReportsSchema = reportsSchema.extend({
	newlyVerified: count,
	// Valid claims that no pending bundle holds; the Block payouts page opens with them.
	leftovers: z.array(z.string()),
})

export type PayoutPendingReports = z.infer<typeof pendingReportsSchema>

const importSchema = z.object({ bundleId: z.string(), wasKnown: z.boolean(), addedSignatures: count })

export type PayoutImport = z.infer<typeof importSchema>

const finishSchema = z.object({ bundleId: z.string().nullable(), transactions: count })

const bundleSchema = z.object({ bundleId: z.string(), transactions: z.array(transactionSchema) })

export type PayoutBundle = z.infer<typeof bundleSchema>

export function payoutIdentity(): Promise<ApiResult<PayoutIdentity>> {
	return tauriCall('payout_admin_identity', {}, identitySchema)
}

export function payoutShowKey(): Promise<ApiResult<PayoutIdentity>> {
	return tauriCall('payout_admin_show_key', {}, identitySchema)
}

export function payoutCheckAsm() {
	return tauriCall('payout_admin_check_asm', {}, z.null())
}

export function payoutLoadDeployment(signersPath: string): Promise<ApiResult<PayoutDeployment>> {
	return tauriCall('payout_admin_load_deployment', { signersPath }, deploymentSchema)
}

export function payoutSignInReview(coordinatorUrl: string): Promise<ApiResult<PayoutSignInReview>> {
	return tauriCall('payout_admin_sign_in_review', { coordinatorUrl }, signInReviewSchema)
}

export function payoutSignIn(reviewId: string): Promise<ApiResult<PayoutSession>> {
	return tauriCall('payout_admin_sign_in', { reviewId }, sessionSchema)
}

export function payoutSignOut(): Promise<ApiResult<null>> {
	return tauriCall('payout_admin_sign_out', {}, z.null())
}

export function payoutOverview(): Promise<ApiResult<PayoutOverview>> {
	return tauriCall('payout_admin_overview', {}, overviewSchema)
}

export function payoutVerifyPendingReports(text: string): Promise<ApiResult<PayoutPendingReports>> {
	return tauriCall('payout_admin_verify_pending_reports', { text }, pendingReportsSchema)
}

// Row actions name the bundle: two bundles can hold the same transaction with different signatures.
export function payoutReviewPending(bundleId: string, txid: string): Promise<ApiResult<PayoutReview>> {
	return tauriCall('payout_admin_review_pending', { bundleId, txid }, reviewSchema)
}

export function payoutSignPending(reviewId: string): Promise<ApiResult<PayoutPasteResult>> {
	return tauriCall('payout_admin_sign_pending', { reviewId }, pasteSchema)
}

// Returns text for the existing clipboard helper; Rust does not access the clipboard.
export function payoutCopySignatures(bundleId: string, txid: string): Promise<ApiResult<string>> {
	return tauriCall('payout_admin_copy_signatures', { bundleId, txid }, z.string())
}

export function payoutPasteSignatures(
	bundleId: string,
	txid: string,
	signatures: string,
): Promise<ApiResult<PayoutPasteResult>> {
	return tauriCall('payout_admin_paste_signatures', { bundleId, txid, signatures }, pasteSchema)
}

export function payoutImportBundle(text: string): Promise<ApiResult<PayoutImport>> {
	return tauriCall('payout_admin_import_bundle', { text }, importSchema)
}

// Returns the bundle file text for the existing file-save helper.
export function payoutExportBundle(bundleId: string): Promise<ApiResult<string>> {
	return tauriCall('payout_admin_export_bundle', { bundleId }, z.string())
}

// The raw transaction (hex) of a fully signed pending PSBT.
export function payoutExportTransaction(bundleId: string, txid: string): Promise<ApiResult<string>> {
	return tauriCall('payout_admin_export_transaction', { bundleId, txid }, z.string())
}

export function payoutRebroadcast(bundleId: string, txid: string): Promise<ApiResult<PayoutBroadcastResult>> {
	return tauriCall('payout_admin_rebroadcast', { bundleId, txid }, broadcastSchema)
}

export function payoutVerifyReports(text: string): Promise<ApiResult<PayoutReports>> {
	return tauriCall('payout_admin_verify_reports', { text }, reportsSchema)
}

// Removing inputs re-bundles the verified set. Rust rechecks chain state and reserves fee
// coins on confirm, using the existing Admin Wallet's first unused change address.
export function payoutBundle(
	verificationId: string,
	feeRateTenths: number,
	removedInputs: string[],
): Promise<ApiResult<PayoutBundle>> {
	return tauriCall('payout_admin_bundle', { verificationId, feeRateTenths, removedInputs }, bundleSchema)
}

export function payoutReviewTransaction(bundleId: string, transactionId: string): Promise<ApiResult<PayoutReview>> {
	return tauriCall('payout_admin_review_transaction', { bundleId, transactionId }, reviewSchema)
}

export function payoutConfirmTransaction(reviewId: string): Promise<ApiResult<PayoutPasteResult>> {
	return tauriCall('payout_admin_confirm_transaction', { reviewId }, pasteSchema)
}

// Closes the Block payouts page. Its bundle was created at the first confirmation; nothing confirmed creates nothing.
export function payoutFinishBlockPayouts() {
	return tauriCall('payout_admin_finish_block_payouts', {}, finishSchema)
}

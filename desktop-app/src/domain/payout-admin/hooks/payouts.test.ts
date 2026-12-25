import assert from 'node:assert/strict'
import { canSign, mapBundles, feeRateTenths, verificationLabel } from '../model/payout-mapping'

const pending = {
	txid: 'tx',
	claimInputs: [
		{ outpoint: 'claim:1', verified: true },
		{ outpoint: 'second:1', verified: false },
	],
	claimInputCount: 2,
	adminsSigned: 1,
	signaturesNeeded: 2,
	signedBy: ['admin'],
	verified: false,
	fullySigned: false,
	unsignedOwnFeeInputs: false,
	broadcast: { error: 'offline' },
}
const sample = {
	hidden: 0,
	bundles: [
		{
			bundleId: 'bundle',
			createdAtUnixSeconds: 0,
			expiresAtUnixSeconds: 90,
			pending: [
				pending,
				{ ...pending, txid: 'other', claimInputs: [{ outpoint: 'third:1', verified: false }], broadcast: null },
			],
		},
	],
	past: [],
	sharedInputs: [
		{ outpoint: 'claim:1', kind: 'claim' as const, txids: ['tx', 'elsewhere'] },
		{ outpoint: 'coin:0', kind: 'feeCoin' as const, txids: ['other', 'elsewhere'] },
	],
	syncError: null,
	refused: [],
}
const [bundle] = mapBundles(sample, 'admin')
const [mapped, other] = bundle.txs
assert.equal(bundle.id, 'bundle')
assert.equal(bundle.expiresAt?.getTime(), 90000)
assert.equal(mapped.verified, false)
assert.equal(mapped.claimInputCount, 2)
assert.equal(mapped.adminsSigned, 1)
assert.equal(mapped.signaturesRequired, 2)
assert.equal(mapped.signedByCurrentUser, true)
assert.deepEqual(mapped.broadcast, { error: 'offline' })
assert.equal(mapped.sharesInput, true)
assert.equal(mapBundles(sample, 'other')[0].txs[0].signedByCurrentUser, false)
// Pasted claim signatures of the fee owner leave Sign while the fee owner's fee input is unsigned.
const waiting = { ...mapped, broadcast: null }
assert.equal(canSign(waiting), false)
assert.equal(canSign({ ...waiting, needsFeeSignature: true }), true)
assert.equal(canSign({ ...waiting, signedByCurrentUser: false }), true)
assert.equal(canSign({ ...waiting, needsFeeSignature: true, fullySigned: true }), false)
assert.equal(canSign({ ...mapped, needsFeeSignature: true }), false)
assert.equal(
	mapBundles(
		{ ...sample, bundles: [{ ...sample.bundles[0], pending: [{ ...pending, unsignedOwnFeeInputs: true }] }] },
		'admin',
	)[0].txs[0].needsFeeSignature,
	true,
)
assert.deepEqual(
	mapped.inputs.map((input) => [input.outpoint, input.verified, input.isConflicting]),
	[
		['claim:1', true, true],
		['second:1', false, false],
	],
)
assert.equal(verificationLabel(mapped), '1/2 Verified')
assert.equal(verificationLabel(other), 'Unverified')
assert.equal(verificationLabel({ ...mapped, verified: true }), 'Verified')
// A shared fee coin marks the transaction, not a claim input.
assert.equal(other.sharesInput, true)
assert.equal(
	other.inputs.some((input) => input.isConflicting),
	false,
)
assert.equal(mapBundles({ ...sample, sharedInputs: [] }, '')[0].txs[0].sharesInput, false)
assert.equal(
	mapBundles({ ...sample, bundles: [{ ...sample.bundles[0], expiresAtUnixSeconds: null }] }, '')[0].expiresAt,
	null,
)
for (const [raw, expected] of [
	['0.1', 1],
	['10000', 100000],
	['2.3', 23],
	['0', null],
	['10000.1', null],
	['1.01', null],
	['1e2', null],
	['', null],
] as const) {
	assert.equal(feeRateTenths(raw), expected)
}

// Route and shared-wallet contracts, following the existing source-wiring tests.
const { readFileSync } = await import('node:fs')
const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8')
const screen = read('../../../screens/payout-admin-screen.tsx')
assert.match(screen, /<WalletSessionControl\s+hideAdminId\s+hideSessionTime/)
assert.doesNotMatch(screen, /Back to multisig selection/)
assert.match(screen, /<DisconnectButton onClick=\{\(\) => void handleDisconnect\(\)\}/)
assert.doesNotMatch(read('../../../screens/wallet-connect-screen.tsx'), /Payout Administrator \(Ledger\)/)
assert.match(read('../../admin-wallet/components/wallet-session-control.tsx'), /hideAdminId=\{hideAdminId\}/)
assert.match(
	read('../components/payout-sign-in-panel.tsx'),
	/<KeyValue label="Expected address" mono>\s*\{identity.expectedAddress\}/,
)

assert.match(read('../components/payout-sign-in-panel.tsx'), /Work offline/)
assert.doesNotMatch(read('../components/payout-admin-dashboard.tsx'), /Import PSBT/)

const app = read('../../../../src-tauri/src/application/payout_admin.rs')
const bundling = app.slice(
	app.indexOf('pub async fn bundle_claims('),
	app.indexOf('pub async fn review_block_payouts_tx'),
)
assert.match(bundling, /release_stale_reservations\(/)
assert.ok(
	bundling.indexOf('release_stale_reservations(') <
		bundling.indexOf('let reserved = wallet_service.reserved_outpoints(&wallet)'),
)
assert.doesNotMatch(bundling, /pending_payout\.expires_at/)
const overview = app.slice(app.indexOf('pub async fn pending_and_past('), app.indexOf('pub async fn import_bundle('))
assert.match(overview, /release_stale_reservations\(/)
const wallet = read('../../../../src-tauri/src/commands/admin_wallet.rs')
const bump = wallet.slice(
	wallet.indexOf('pub async fn admin_wallet_bump_fee('),
	wallet.indexOf('pub async fn admin_wallet_estimate_send'),
)
assert.ok(bump.indexOf('refresh_own_pending_reservations().await?') < bump.indexOf('.bump_fee('))

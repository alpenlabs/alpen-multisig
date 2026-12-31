import assert from 'node:assert/strict'
import { asmAdmin } from './asm-admin'
import { linkBundles } from '@/hooks/use-asm'
import type { AsmBundle, AsmOverview } from '@/types/asm-admin'

const maxSequence = '18446744073709551615'
const authority = 'strata_admin'
const scope = { authority } as const
const bundle: AsmBundle = {
	authority,
	bundleId: 'parent',
	seqNo: maxSequence,
	actionType: 'council_signer_update',
	actionHex: '0100',
	title: 'Council rotation',
	status: 'awaiting_enactment',
	unverified: false,
	finalIn: null,
	signedBy: ['02aa'],
	threshold: 1,
	createdAtUnixSeconds: 1,
	expiresAtUnixSeconds: 2,
	activationHeight: 128,
	updateIdInQueue: 0,
	isCancelable: false,
	cancelBundleId: 'cancel',
	target: null,
	canSend: false,
	ownSends: [
		{
			commitTxid: 'commit',
			revealTxid: 'reveal',
			childTxid: 'child',
			commit: { status: 'mined', height: 80 },
			reveal: { status: 'mempool' },
			child: { status: 'refused', reason: 'fee' },
			canRaise: false,
			packageRefused: false,
			checkedAtUnixSeconds: 10,
			saveBundle: false,
		},
	],
}
const cancel: AsmBundle = {
	...bundle,
	bundleId: 'cancel',
	seqNo: '1',
	actionType: 'cancel',
	actionHex: '0001',
	title: 'Cancel',
	status: 'pending',
	target: { updateId: 0, actionHex: bundle.actionHex, queued: true },
	updateIdInQueue: null,
	activationHeight: null,
	cancelBundleId: null,
}
const view: AsmOverview = {
	asmHeight: 123,
	signers: ['admin'],
	bundles: [bundle, cancel],
}
const sync = {
	syncError: { code: 'signed_out', message: 'Please sign in' },
	refused: [],
}
const [parent, cancellation] = linkBundles(view.bundles)
assert.equal(parent.cancelProposal, cancel)
assert.equal(cancellation.targetProposal, bundle)
assert.equal(linkBundles([cancel])[0].targetProposal, null)
assert.equal(linkBundles([cancel, { ...bundle, actionHex: 'ffff' }])[0].targetProposal, null)
assert.equal(linkBundles([cancel, { ...bundle, updateIdInQueue: 1 }])[0].targetProposal, null)

let response: unknown = view
let args: unknown
Object.assign(globalThis, {
	window: {
		__TAURI_INTERNALS__: {
			invoke: async (_command: string, input: unknown) => {
				args = input
				return response
			},
		},
	},
})

assert.deepEqual(await asmAdmin('asm_admin_overview', scope), { ok: true, data: view })
assert.deepEqual(args, scope)
for (const invalid of [{ status: 'new_status' }, { unverified: undefined }, { finalIn: undefined }]) {
	response = { ...view, bundles: [{ ...bundle, ...invalid }] }
	assert.equal((await asmAdmin('asm_admin_overview', scope)).ok, false)
}

response = sync
const online = { authority, baseUrl: 'http://localhost:3000' } as const
assert.deepEqual(await asmAdmin('asm_admin_sync', online), { ok: true, data: sync })
assert.deepEqual(args, online)
response = view
assert.equal((await asmAdmin('asm_admin_sync', online)).ok, false)

response = true
assert.deepEqual(await asmAdmin('asm_admin_look_up_outcomes', { authority }), { ok: true, data: true })
assert.deepEqual(args, { authority })

for (const invalid of ['-1', '1.1', '1e9', '', '18446744073709551616', Number(maxSequence)]) {
	response = invalid
	const result = await asmAdmin('asm_admin_next_seq_no', scope)
	assert.ok(!result.ok && result.errorCode === 'ipc_schema_mismatch')
}

const text = '{"seqNo":18446744073709551615}\n'
response = { bundleId: 'parent', leftOut: [{ bundleId: 'parent', signerPubkey: '02bb', reason: 'Not a signer' }] }
assert.deepEqual(await asmAdmin('asm_admin_import_bundle', { authority, text }), { ok: true, data: response })
assert.deepEqual(args, { authority, text })
response = text
assert.deepEqual(await asmAdmin('asm_admin_export_bundle', { authority, bundleId: 'parent' }), { ok: true, data: text })

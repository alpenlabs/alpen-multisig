import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { renderToStaticMarkup } from 'react-dom/server'
import { Routes, Route, StaticRouter } from 'react-router-dom'
import { NodeConfigContext, type NodeConfigContextValue } from '@/contexts/node-config-context'
import { SessionContext, type SessionContextValue } from '@/contexts/session-context'
import { AsmContext, linkBundles } from '@/hooks/use-asm'
import type { AsmBundle } from '@/types/asm-admin'
import { AuthRole } from '@/types'

// Supply the two assets that Vite normally injects into ScreenShell.
Object.assign(globalThis, { __APP_VERSION__: 'test' })
registerHooks({
	load(url, context, next) {
		if (url.endsWith('.png')) return { format: 'module', source: "export default 'icon.png'", shortCircuit: true }
		return next(url, context)
	},
})
const { ProposalDetailScreen } = await import('../proposal-detail-screen')
const { CancelProposalScreen } = await import('../cancel-proposal-screen')

const failure = {
	code: 'broadcast_failed',
	message: 'The node refused the commit.',
	commitTxHex: '0100aa',
	revealTxHex: '0200bb',
	childTxHex: '0300cc',
} as const
const session = {
	selectedRole: AuthRole.StrataSecurityCouncil,
	wallet: {},
	adapter: { vendor: 'mnemonic' },
} as SessionContextValue
const node = { config: null, localNodeStatus: null } as NodeConfigContextValue

for (const cancel of [false, true]) {
	const bundle: AsmBundle = {
		bundleId: 'id',
		seqNo: '1',
		authority: 'security_council',
		title: 'Proposal #1',
		actionHex: cancel ? '00010000000a' : '010a',
		actionType: cancel ? 'cancel' : 'defcon_3',
		threshold: 1,
		signedBy: ['02aa'],
		status: 'approved',
		createdAtUnixSeconds: 1,
		expiresAtUnixSeconds: 604801,
		activationHeight: null,
		updateIdInQueue: null,
		isCancelable: false,
		cancelBundleId: null,
		target: cancel ? { title: 'Defcon 3', updateId: 1, actionHex: '010a', queued: true } : null,
		canSend: false,
		ownSends: [
			{
				commitTxid: 'commit',
				revealTxid: 'reveal',
				childTxid: 'child',
				commit: { status: 'refused', reason: failure.message },
				reveal: { status: 'missing' },
				child: { status: 'missing' },
				packageRefused: false,
				checkedAtUnixSeconds: 1,
				canRaise: false,
				saveBundle: false,
				failure,
			},
		],
	}
	function render(bundle: AsmBundle) {
		const overview = { unknownUpdates: [], asmHeight: 1, signers: [], bundles: [bundle], syncError: null, refused: [] }
		const view = {
			authority: bundle.authority,
			signerPubkey: null,
			proposals: linkBundles(overview.bundles),
			overview,
			refresh: async () => overview,
		}
		return renderToStaticMarkup(
			<NodeConfigContext.Provider value={node}>
				<SessionContext.Provider value={session}>
					<AsmContext.Provider value={view}>
						<StaticRouter location={cancel ? '/proposals/id/cancel' : '/proposals/id'}>
							<Routes>
								<Route path="/proposals/:actionId" element={<ProposalDetailScreen />} />
								<Route path="/proposals/:actionId/cancel" element={<CancelProposalScreen />} />
							</Routes>
						</StaticRouter>
					</AsmContext.Provider>
				</SessionContext.Provider>
			</NodeConfigContext.Provider>,
		)
	}
	const html = render(bundle)
	assert.ok(
		render({ ...bundle, ownSends: [], sendUnavailable: 'Cannot reach Electrum' }).includes('Cannot reach Electrum'),
	)

	for (const text of [
		'Send failed',
		'Refused — ' + failure.message,
		'Not in the mempool',
		failure.message,
		'Send manually',
		failure.commitTxHex,
		failure.revealTxHex,
		failure.childTxHex,
	]) {
		assert.ok(html.includes(text), bundle.actionType + ' must show ' + text)
	}

	const [send] = bundle.ownSends
	const uncertain = render({
		...bundle,
		ownSends: [
			{
				...send,
				commit: { status: 'unknown', reason: 'Connection lost' },
				failure: { ...failure, message: 'Connection lost' },
			},
		],
	})
	assert.ok(uncertain.includes('Not confirmed yet'))
	assert.ok(uncertain.includes('The app will keep trying'))
	assert.ok(uncertain.includes(failure.childTxHex))
	assert.ok(!uncertain.includes('Send failed'))
	const mempool = { status: 'mempool' } as const
	const refused = { status: 'refused', reason: 'Fee too low' } as const
	const waiting = { ...send, commit: mempool, reveal: mempool, child: mempool, canRaise: true, failure: undefined }
	const path = cancel ? '/proposals/id/cancel' : '/proposals/id'

	for (const [proposal, canSend, canRaise] of [
		[{ ...bundle, canSend: true, ownSends: [] }, true, false],
		[{ ...bundle, ownSends: [waiting] }, false, true],
		[{ ...bundle, canSend: true, ownSends: [{ ...waiting, commit: refused, canRaise: false }] }, true, false],
		[
			{ ...bundle, canSend: true, ownSends: [{ ...waiting, reveal: refused, child: refused, packageRefused: true }] },
			true,
			true,
		],
		[{ ...bundle, status: 'expired', ownSends: [{ ...waiting, canRaise: false }] }, false, false],
	] as const) {
		const rendered = render({ ...proposal, ownSends: [...proposal.ownSends] })
		assert.equal(rendered.includes('>Send</button>'), canSend)
		assert.equal(rendered.includes('>Raise fee</a>'), canRaise)
		assert.equal(rendered.includes(path + '/broadcast?raise=reveal'), canRaise)
		assert.equal(rendered.includes('Your send'), 0 < proposal.ownSends.length)
		assert.equal(rendered.includes('Refused — Fee too low'), proposal.canSend && 0 < proposal.ownSends.length)
	}
}

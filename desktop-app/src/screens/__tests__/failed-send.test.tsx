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
	message: 'Commit accepted. Reveal delivery is uncertain.',
	commitTxHex: '0100aa',
	revealTxHex: '0200bb',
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
		target: cancel ? { updateId: 1, actionHex: '010a', queued: true } : null,
		canSend: false,
		ownSends: [
			{
				commitTxid: 'commit',
				revealTxid: 'reveal',
				childTxid: 'child',
				commit: { status: 'mempool' },
				reveal: { status: 'unknown', reason: failure.message },
				child: { status: 'missing' },
				packageRefused: false,
				checkedAtUnixSeconds: 1,
				canRaise: false,
				saveBundle: false,
				failure,
			},
		],
	}
	const overview = { asmHeight: 1, signers: [], bundles: [bundle], syncError: null, refused: [] }
	const view = {
		authority: bundle.authority,
		signerPubkey: null,
		proposals: linkBundles(overview.bundles),
		overview,
		refresh: async () => overview,
	}
	const html = renderToStaticMarkup(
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

	for (const text of ['Send failed', failure.message, 'Send manually', failure.commitTxHex, failure.revealTxHex]) {
		assert.ok(html.includes(text), bundle.actionType + ' must show ' + text)
	}
}

import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import { renderToStaticMarkup } from 'react-dom/server'
import { Routes, Route, StaticRouter } from 'react-router-dom'
import { NodeConfigContext, type NodeConfigContextValue } from '@/contexts/node-config-context'
import { SessionContext, type SessionContextValue } from '@/contexts/session-context'
import { AsmContext, linkBundles } from '@/hooks/use-asm'
import type { AsmBundle, UnknownUpdate } from '@/types/asm-admin'
import { AuthRole } from '@/types'

Object.assign(globalThis, { __APP_VERSION__: 'test' })
registerHooks({
	load(url, context, next) {
		if (url.endsWith('.png')) return { format: 'module', source: "export default 'icon.png'", shortCircuit: true }

		return next(url, context)
	},
})
const { ProposalsDashboardScreen } = await import('../proposals-dashboard-screen')
const { CancelProposalSignScreen } = await import('../cancel-proposal-sign-screen')

const session = {
	selectedRole: AuthRole.StrataSecurityCouncil,
	wallet: {},
	adapter: { vendor: 'mnemonic' },
} as SessionContextValue
const node = { config: null, localNodeStatus: null } as NodeConfigContextValue
const update: UnknownUpdate = {
	updateId: 7,
	actionHex: '010a',
	actionType: 'defcon_3',
	title: 'Defcon 3',
	activationHeight: 110,
	isCancelable: true,
	cancelBundleId: null,
}
const cancel: AsmBundle = {
	bundleId: 'cancel-bundle',
	seqNo: '2',
	authority: 'security_council',
	title: 'Cancel #2',
	actionHex: '00070000000a',
	actionType: 'cancel',
	threshold: 2,
	signedBy: ['02aa'],
	status: 'pending',
	createdAtUnixSeconds: 1,
	expiresAtUnixSeconds: 604801,
	activationHeight: null,
	updateIdInQueue: null,
	isCancelable: false,
	cancelBundleId: null,
	target: { title: update.title, updateId: update.updateId, actionHex: update.actionHex, queued: true },
	canSend: false,
	ownSends: [],
}

function render(path: string, bundles: AsmBundle[], unknownUpdates: UnknownUpdate[]) {
	const overview = { asmHeight: 105, signers: [], bundles, unknownUpdates }
	const view = {
		authority: cancel.authority,
		signerPubkey: '02bb',
		proposals: linkBundles(bundles),
		overview,
		refresh: async () => overview,
	}

	return renderToStaticMarkup(
		<NodeConfigContext.Provider value={node}>
			<SessionContext.Provider value={session}>
				<AsmContext.Provider value={view}>
					<StaticRouter
						location={{ pathname: path, state: { updateId: update.updateId, actionHex: update.actionHex } }}
					>
						<Routes>
							<Route path="/proposals" element={<ProposalsDashboardScreen />} />
							<Route path="/proposals/:actionId/cancel/sign" element={<CancelProposalSignScreen />} />
						</Routes>
					</StaticRouter>
				</AsmContext.Provider>
			</SessionContext.Provider>
		</NodeConfigContext.Provider>,
	)
}

const dashboard = render('/proposals', [], [update])
assert.match(dashboard, /In progress<span[^>]*>1<\/span>/)
assert.doesNotMatch(dashboard, /No pending proposals|Proposal #|Queue update ID/)
for (const text of [
	'e2e-unknown-update-card',
	'e2e-unknown-update-cancel',
	update.title,
	'Not shared with this app',
	'Awaiting enactment',
	'Activation in block',
	'110',
]) {
	assert.ok(dashboard.includes(text), text)
}

const linked = [{ ...update, isCancelable: false, cancelBundleId: cancel.bundleId }]
assert.match(render('/proposals', [cancel], linked), /1 of 2<\/span> cancellation signature collected/)

const initiate = render('/proposals/queued/cancel/sign', [], [update])
assert.match(initiate, /Initiate cancel/)
assert.match(initiate, /Defcon 3/)
const approve = render('/proposals/cancel-bundle/cancel/sign', [cancel], linked)
assert.match(approve, /Sign cancel/)
assert.match(approve, /Defcon 3/)
assert.match(approve, /Activation in block/)
assert.doesNotMatch(approve, /Proposal #|Queue update ID/)
assert.doesNotMatch(initiate, /Queue update ID|#7/)
assert.match(render('/proposals/queued/cancel/sign', [], []), /This update cannot be canceled here/)

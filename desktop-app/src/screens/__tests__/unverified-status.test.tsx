// If an outcome comes from the coordinator, then every screen that shows the outcome says "unverified".
// If it is not final yet, then the screens say when it is. Each screen is rendered with both sources.
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import type { ReactNode } from 'react'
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
const { ProposalsDashboardScreen } = await import('../proposals-dashboard-screen')
const { PastTab } = await import('@/domain/proposals-dashboard/components/proposals-dashboard')

const session = {
	selectedRole: AuthRole.StrataSecurityCouncil,
	wallet: {},
	adapter: { vendor: 'mnemonic' },
} as SessionContextValue
const node = { config: null, localNodeStatus: null } as NodeConfigContextValue
const VERIFIED_GREEN = '#059669'
const BANNER_HIGHLIGHT = 'bg-highlight-surface'
const CHECK_ICON = 'M8 12l2.5 2.5L16 9'

const update: AsmBundle = {
	bundleId: 'update',
	seqNo: '1',
	authority: 'security_council',
	title: 'Proposal #1',
	actionHex: '010a',
	actionType: 'defcon_3',
	threshold: 1,
	signedBy: ['02aa'],
	status: 'enacted',
	unverified: false,
	finalIn: null,
	createdAtUnixSeconds: 1,
	expiresAtUnixSeconds: 604801,
	activationHeight: 110,
	updateIdInQueue: 7,
	isCancelable: false,
	cancelBundleId: 'cancel',
	target: null,
	canSend: false,
	ownSends: [],
}
const cancel: AsmBundle = {
	...update,
	bundleId: 'cancel',
	seqNo: '2',
	title: 'Cancel #2',
	actionHex: '00010000000a',
	actionType: 'cancel',
	activationHeight: null,
	updateIdInQueue: null,
	cancelBundleId: null,
	target: { updateId: 7, actionHex: update.actionHex, queued: false },
}
const nothing = () => {}

function render(bundles: AsmBundle[], path: string, element: ReactNode, location: string) {
	const overview = { asmHeight: 120, signers: [], bundles }
	const view = {
		authority: update.authority,
		signerPubkey: null,
		proposals: linkBundles(bundles),
		overview,
		refresh: async () => overview,
	}

	return renderToStaticMarkup(
		<NodeConfigContext.Provider value={node}>
			<SessionContext.Provider value={session}>
				<AsmContext.Provider value={view}>
					<StaticRouter location={location}>
						<Routes>
							<Route path={path} element={element} />
						</Routes>
					</StaticRouter>
				</AsmContext.Provider>
			</SessionContext.Provider>
		</NodeConfigContext.Provider>,
	)
}

const detail = (bundles: AsmBundle[]) =>
	render(bundles, '/proposals/:actionId', <ProposalDetailScreen />, '/proposals/update')
const cancelScreen = (bundles: AsmBundle[]) =>
	render(bundles, '/proposals/:actionId/cancel', <CancelProposalScreen />, '/proposals/cancel/cancel')
const dashboard = (bundles: AsmBundle[]) => render(bundles, '/proposals', <ProposalsDashboardScreen />, '/proposals')
const past = (bundles: AsmBundle[]) =>
	render(
		bundles,
		'/proposals',
		<PastTab
			proposals={linkBundles(bundles)}
			totalProposals={bundles.length}
			page={1}
			totalPages={1}
			signerPubkey={null}
			currentBlockHeight={120}
			changedNothing={new Set()}
			safeHarborActivated={false}
			onPageChange={nothing}
			onSignProposal={nothing}
			onBroadcastProposal={nothing}
			onViewProposal={nothing}
			onCancelProposal={nothing}
		/>,
		'/proposals',
	)

for (const [status, label] of [
	['enacted', 'Enacted'],
	['canceled', 'Canceled'],
	['superseded', 'Superseded'],
] as const) {
	const verified = { ...update, status }
	const claimed = { ...verified, unverified: true }
	const claimedCancel = { ...cancel, status, unverified: true }

	for (const screen of [past, detail]) {
		const html = screen([claimed])
		assert.ok(html.includes(label + ', unverified'), screen.name + ' ' + status)
		assert.ok(html.includes('This outcome comes from the coordinator.'))
		assert.ok(!html.includes(VERIFIED_GREEN))
		assert.ok(!html.includes('>Send<') && !html.includes('>Sign<') && !html.includes('Cancel this proposal'))

		const own = screen([verified])
		assert.ok(own.includes(label) && !own.includes('unverified') && !own.includes('coordinator'))
		assert.ok(!own.includes('final in'))
		assert.ok(screen([{ ...verified, finalIn: 3 }]).includes(`${label}, final in 3 blocks`))
		assert.ok(screen([{ ...claimed, finalIn: 3 }]).includes(`${label}, unverified, final in 3 blocks`))
	}

	// The detail screen of the update also names the status of its cancel.
	const banner = detail([verified, claimedCancel])
	assert.ok(banner.includes(`Cancellation ${status}, unverified`))
	assert.ok(banner.includes('This outcome comes from the coordinator.'))
	assert.ok(!banner.includes(BANNER_HIGHLIGHT), 'an outcome from the coordinator has the neutral look')
	const ownBanner = detail([verified, { ...cancel, status }])
	assert.ok(ownBanner.includes(BANNER_HIGHLIGHT) && !ownBanner.includes('unverified'))

	const card = cancelScreen([claimedCancel])
	assert.ok(card.includes(`Cancellation ${status}, unverified. This outcome comes from the coordinator.`))
	assert.ok(!card.includes(CHECK_ICON))
	assert.ok(!cancelScreen([{ ...cancel, status }]).includes('unverified'))
	assert.ok(cancelScreen([{ ...cancel, status, finalIn: 1 }]).includes(`Cancellation ${status}, final in 1 block.`))

	// The cancel screen names the status of the update being canceled.
	const target = cancelScreen([claimed, { ...cancel, status }])
	assert.ok(target.includes(label + ', unverified'))
	assert.ok(!target.includes('has already been enacted'))

	// The mark moves no proposal to another tab and changes no count.
	const active: AsmBundle = { ...update, bundleId: 'active', status: 'pending', cancelBundleId: null }
	assert.equal(dashboard([claimed, active]), dashboard([verified, active]))
}

assert.ok(cancelScreen([cancel]).includes(CHECK_ICON), 'a verified cancel keeps its check mark')
assert.ok(cancelScreen([update, cancel]).includes('has already been enacted'))

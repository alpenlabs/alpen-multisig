// useDecodedProposal: only a verified Enacted means that the current ASM values already include the change.
// The hook runs in the real React renderer. Its component renders nothing, so a stub of the DOM is enough.
import assert from 'node:assert/strict'
import { createRoot } from 'react-dom/client'
import { AsmContext } from '@/hooks/use-asm'
import type { AsmBundle } from '@/types/asm-admin'
import { useDecodedProposal, type DecodedProposalData } from '../use-decoded-proposal'

const INSTALLED = { address: 'installed', addressHex: '0451bb' }
const PROPOSED = { address: 'proposed', addressHex: '0451aa' }
const responses: Record<string, unknown> = {
	get_safe_harbor_status: { ...INSTALLED, activated: false },
	get_multisig_config: { signers: ['first', 'added'], threshold: 1 },
}
const listeners = { addEventListener() {}, removeEventListener() {} }
Object.assign(globalThis, {
	window: {
		...listeners,
		HTMLIFrameElement: class {},
		__TAURI_INTERNALS__: { invoke: async (command: string) => responses[command] },
	},
})
const document = { ...listeners, nodeType: 9, activeElement: null, defaultView: globalThis.window }
const container = { ...listeners, nodeType: 1, tagName: 'DIV', ownerDocument: document, textContent: '' }
Object.assign(globalThis, { document })

const bundle: AsmBundle = {
	bundleId: 'id',
	seqNo: '1',
	authority: 'strata_admin',
	title: 'Proposal #1',
	actionHex: 'aa',
	actionType: 'safe_harbor_address_update',
	threshold: 1,
	signedBy: [],
	status: 'enacted',
	unverified: true,
	finalIn: null,
	createdAtUnixSeconds: 1,
	expiresAtUnixSeconds: 604801,
	activationHeight: null,
	updateIdInQueue: null,
	isCancelable: false,
	cancelBundleId: null,
	target: null,
	canSend: false,
	ownSends: [],
}
const root = createRoot(container as unknown as Element)
let renders: DecodedProposalData[] = []

function Probe({ proposal }: { proposal: AsmBundle }) {
	renders.push(useDecodedProposal(proposal))

	return null
}

async function decode(proposal: AsmBundle): Promise<DecodedProposalData> {
	renders = []
	root.render(
		<AsmContext.Provider
			value={{
				authority: bundle.authority,
				signerPubkey: null,
				proposals: [],
				overview: null,
				refresh: async () => null,
			}}
		>
			<Probe proposal={proposal} />
		</AsmContext.Provider>,
	)

	for (let attempt = 0; attempt < 200; attempt++) {
		await new Promise((resolve) => setTimeout(resolve, 5))
		const current = renders[renders.length - 1]

		if (current && !current.isLoading) {
			assert.ok(renders[0].isLoading, 'the first render must not show the previous result')

			return current
		}
	}

	throw new Error('the proposal was never decoded')
}

const verified = { ...bundle, unverified: false }

// Each step changes only the flag, so the hook must read again and drop the previous result.
responses.decode_action_hex = { kind: 'safe_harbor_address_update', ...PROPOSED }

for (const [proposal, from] of [
	[bundle, INSTALLED],
	[verified, null],
	[bundle, INSTALLED],
] as const) {
	assert.deepEqual((await decode(proposal)).safeHarborChange, { from, to: PROPOSED })
}

responses.decode_action_hex = {
	kind: 'multisig_update',
	role: 'strata_admin',
	addKeys: ['new'],
	removeKeys: [],
	newThreshold: 2,
}
const rotation = { ...bundle, bundleId: 'rotation' }
const claimed = (await decode(rotation)).signerSetChange
assert.deepEqual(
	claimed?.rows.filter((row) => row.isAdded).map((row) => row.adminId),
	['new'],
	'the proposed addition stays visible',
)
assert.deepEqual([claimed?.thresholdBefore, claimed?.thresholdAfter], [1, 2])
const own = (await decode({ ...rotation, unverified: false })).signerSetChange
assert.deepEqual([own?.thresholdBefore, own?.thresholdAfter], [null, 1])

root.unmount()

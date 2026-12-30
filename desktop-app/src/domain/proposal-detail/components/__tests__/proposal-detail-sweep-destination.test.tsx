// ProposalDetail — a Safe Harbor update names its proposed sweep destination even when the installed one can't be
// read (H6).

import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { AsmContext, type Proposal } from '@/hooks/use-asm'
import { NOTHING_DECODED } from '../../hooks/use-decoded-proposal.ts'
import { ProposalDetail } from '../proposal-detail.tsx'

const PROPOSED = { address: 'bcrt1pproposeddestination', addressHex: '0451aa00' }
const INSTALLED = { address: 'bcrt1pinstalleddestination', addressHex: '0451bb11' }

const PROPOSAL: Proposal = {
	bundleId: 'id',
	actionHex: 'aa',
	seqNo: '1',
	authority: 'strata_admin',
	actionType: 'safe_harbor_address_update',
	title: 'Proposal #1 - Safe Harbor address update',
	signedBy: [],
	status: 'pending',
	unverified: false,
	finalIn: null,
	threshold: 2,
	createdAtUnixSeconds: 1,
	expiresAtUnixSeconds: 604801,
	activationHeight: null,
	updateIdInQueue: null,
	isCancelable: false,
	cancelBundleId: null,
	cancelProposal: null,
	targetProposal: null,
	target: null,
	canSend: false,
	ownSends: [],
}

function render(decodedData: typeof NOTHING_DECODED) {
	return renderToStaticMarkup(
		<AsmContext.Provider
			value={{
				authority: PROPOSAL.authority,
				signerPubkey: 'key',
				proposals: [PROPOSAL],
				overview: null,
				refresh: async () => null,
			}}
		>
			<ProposalDetail
				proposal={PROPOSAL}
				signerPubkey={null}
				decodedData={decodedData}

				onSign={() => {}}
				onBroadcast={() => {}}
			/>
		</AsmContext.Provider>,
	)
}

const proposedOnly = render({ ...NOTHING_DECODED, safeHarborProposed: PROPOSED })
assert.ok(proposedOnly.includes('Sweep destination'), 'the section renders without an installed destination')
assert.ok(proposedOnly.includes('Proposed'), 'the lone destination is labeled as the proposed one')
assert.ok(proposedOnly.includes(PROPOSED.address), 'the proposed address is shown')
assert.ok(proposedOnly.includes(PROPOSED.addressHex), 'the proposed BOSD descriptor is shown')
assert.ok(proposedOnly.includes('Safe Harbor address update'), 'the title names the action')
console.log('ProposalDetail: proposed destination without installed destination OK')

const comparison = render({
	...NOTHING_DECODED,
	safeHarborProposed: PROPOSED,
	safeHarborChange: { from: INSTALLED, to: PROPOSED },
})
assert.ok(comparison.includes('Current'), 'the comparison shows the installed destination column')
assert.ok(comparison.includes(INSTALLED.address), 'the installed address is shown')
assert.ok(comparison.includes(PROPOSED.address), 'the proposed address is shown')
console.log('ProposalDetail: installed vs proposed comparison OK')

const otherAction = render(NOTHING_DECODED)
assert.ok(!otherAction.includes('Sweep destination'), 'no section for an action without a destination')
console.log('ProposalDetail: no section for other actions OK')
assert.ok(!otherAction.includes('Proposed'), 'the Proposed label belongs to the destination section only')

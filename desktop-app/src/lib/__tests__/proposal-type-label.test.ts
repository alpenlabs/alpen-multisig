// proposal-type-label — the one Defcon 3 change with no compiler net.
//
// `inferProposalTypeLabel` is a chain of `if`s ending in `return 'Unknown'`, so a missing arm is
// not a build failure: it is a dashboard, a detail view and a sign-screen header that all name the
// action wrongly. Its two silent failure modes — the arm left out (`Unknown`) and the arm copied
// from the line above it — are both caught by asserting the exact label.

import assert from 'node:assert/strict'
import { inferProposalTypeLabel } from '../proposal-type-label.ts'
import type { AsmActionType, AsmAuthority } from '../../types/asm-admin'
function proposal(actionType: AsmActionType, authority: AsmAuthority = 'security_council') {
	return { actionType, authority }
}
assert.equal(inferProposalTypeLabel(proposal('defcon_3')), 'Defcon 3')

assert.equal(inferProposalTypeLabel(proposal('defcon_1')), 'Defcon 1')

assert.equal(inferProposalTypeLabel(proposal('cancel')), 'Cancel')
// The authority still disambiguates a multisig update, and Defcon 3 must not have disturbed it.
assert.equal(inferProposalTypeLabel(proposal('multisig_update', 'sequencer_manager')), 'Sequencer update')
assert.equal(inferProposalTypeLabel(proposal('multisig_update', 'strata_admin')), 'Signer update')

// A council rotation's proposal authority IS `strata_admin` (the existing `multisig_update` arm
// above derives its label from that same authority), so passing `strata_admin` explicitly here
// proves the new label comes from `actionType`, not from a copy of the authority-branching logic.
assert.equal(
	inferProposalTypeLabel(proposal('council_signer_update', 'strata_admin')),
	'Security Council signer update',
)

console.log('proposal-type-label: all assertions passed.')

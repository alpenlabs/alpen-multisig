import type { AsmBundle } from '@/types/asm-admin'

export function inferProposalTypeLabel(proposal: Pick<AsmBundle, 'actionType' | 'authority'>): string {
	if (proposal.actionType === 'cancel') return 'Cancel'
	if (proposal.actionType === 'vk_update') return 'Verification key update'
	if (proposal.actionType === 'operator_set_update') return 'Operator set update'
	if (proposal.actionType === 'sequencer_key_update') return 'Sequencer key update'
	if (proposal.actionType === 'defcon_1') return 'Defcon 1'
	if (proposal.actionType === 'defcon_3') return 'Defcon 3'
	if (proposal.actionType === 'council_signer_update') return 'Security Council signer update'
	if (proposal.actionType === 'safe_harbor_address_update') return 'Safe Harbor address update'
	if (proposal.actionType === 'multisig_update') {
		return proposal.authority.toLowerCase().includes('sequencer') ? 'Sequencer update' : 'Signer update'
	}
	return 'Unknown'
}

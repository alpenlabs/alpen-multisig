import type { AsmStatus, AsmBundle } from '@/types/asm-admin'
import { harborFrozeDestination } from './safe-harbor-redundancy'
export type DisplayStatus = AsmStatus | 'quorum_reached'

export type StatusStyle = {
	bg: string
	text: string
	border: string
	dot: string
	label: string
}

export const PROPOSAL_STATUS_STYLE: Record<DisplayStatus, StatusStyle> = {
	pending: {
		bg: 'var(--color-highlight-surface)',
		text: 'var(--color-emphasis)',
		border: 'var(--color-accent-border)',
		dot: 'var(--color-emphasis)',
		label: 'Pending',
	},
	approved: { bg: '#eff6ff', text: '#2563eb', border: '#bfdbfe', dot: '#2563eb', label: 'Approved' },

	quorum_reached: { bg: '#eff6ff', text: '#2563eb', border: '#bfdbfe', dot: '#2563eb', label: 'Quorum reached' },
	awaiting_enactment: {
		bg: '#f0fdf9',
		text: '#0f766e',
		border: '#99f6e4',
		dot: '#0f9d7a',
		label: 'Awaiting enactment',
	},
	enacted: { bg: '#ecfdf5', text: '#059669', border: '#a7f3d0', dot: '#059669', label: 'Enacted' },
	canceled: {
		bg: 'var(--color-danger-surface)',
		text: 'var(--color-danger)',
		border: 'var(--color-danger-border)',
		dot: 'var(--color-danger)',
		label: 'Canceled',
	},
	expired: { bg: '#f9fafb', text: '#6b7280', border: '#e5e7eb', dot: '#6b7280', label: 'Expired' },

	outcome_unknown: { bg: '#f9fafb', text: '#6b7280', border: '#e5e7eb', dot: '#6b7280', label: 'Outcome unknown' },
	superseded: { bg: '#f9fafb', text: '#6b7280', border: '#e5e7eb', dot: '#6b7280', label: 'Superseded' },
}

export function proposalDisplayStatus({ status, actionType }: Pick<AsmBundle, 'status' | 'actionType'>): DisplayStatus {
	return status === 'approved' && actionType === 'defcon_1' ? 'quorum_reached' : status
}

export function showsActivationCountdown(proposal: Pick<AsmBundle, 'status' | 'activationHeight'>) {
	return proposal.status === 'awaiting_enactment' && proposal.activationHeight !== null
}

export function isTerminalProposalStatus(status: AsmStatus) {
	return status !== 'pending' && status !== 'approved' && status !== 'awaiting_enactment'
}

export function outcomeExplanation(proposal: Pick<AsmBundle, 'status' | 'actionType'>, harborActive: boolean) {
	if (proposal.status === 'outcome_unknown')
		return 'The app was not open when the update left the ASM queue, or could not read its effect.'
	if (harborFrozeDestination(proposal, harborActive))
		return 'The safe harbor is already active, so the bridge\u2019s destination is frozen: this transaction was mined and the ASM accepted it, and nothing changed. The signatures are bound to a sequence number that is now spent, and a replacement would be discarded the same way while the harbor is up. The commit and reveal fees were spent.'
	if (proposal.status === 'superseded')
		return 'Another action used the sequence number, or the ASM did not apply the update.'
	return null
}

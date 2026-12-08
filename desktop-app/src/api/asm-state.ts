import type { SequenceNumber } from '@/lib/sequence-number'
import type { AsmProposalState, CollectedSigners } from '@/lib/asm-proposal-state'
import { z } from 'zod'
import type { ApiResult } from '@/types'
import { tauriCall } from '@/api/tauri-bridge'
import {
	authorityMembershipsSchema,
	currentVkSchema,
	multisigConfigSchema,
	safeHarborStatusSchema,
} from '@/api/ipc-schemas'

export type MultisigConfig = {
	signers: string[]
	threshold: number
}

export type AuthorityMemberships = Record<string, boolean>

export type SafeHarborStatus = {
	activated: boolean
	/** BOSD descriptor of the current destination — what a signer's device displays. */
	addressHex: string
	/** The same destination as an address on the active network; empty if it could not be rendered. */
	address: string
}

export type CurrentVk = {
	typeId: number
	typeName: string
	conditionHex: string
}

export function getMultisigConfig(authority: string): Promise<ApiResult<MultisigConfig>> {
	return tauriCall('get_multisig_config', { authority }, multisigConfigSchema)
}

export function checkAuthorityMemberships(pubkeyHex: string): Promise<ApiResult<AuthorityMemberships>> {
	return tauriCall('check_authority_memberships', { pubkeyHex }, authorityMembershipsSchema)
}

export function getCurrentVk(): Promise<ApiResult<CurrentVk>> {
	return tauriCall('get_current_vk', {}, currentVkSchema)
}

export function getCurrentOperators(): Promise<ApiResult<string[]>> {
	return tauriCall('get_current_operators', {}, z.array(z.string()))
}

export function getSafeHarborStatus(): Promise<ApiResult<SafeHarborStatus>> {
	return tauriCall('get_safe_harbor_status', {}, safeHarborStatusSchema)
}

export function getBitcoinBlockHeight(): Promise<ApiResult<number>> {
	return tauriCall('get_bitcoin_block_height', {}, z.number())
}

export async function getProposalState(
	actionHex: string,
	seqNo: SequenceNumber,
	collected: CollectedSigners,
): Promise<AsmProposalState> {
	const response = await tauriCall(
		'get_proposal_state',
		{ actionHex, seqNo, collected },
		z.object({
			kind: z.enum([
				'open',
				'too_early',
				'stale_signatures',
				'queued',
				'sequence_number_used',
				'target_not_queued',
				'unknown',
			]),
		}),
	)

	return response.ok ? response.data.kind : 'unknown'
}

import { z } from 'zod'
import type { ApiResult } from '@/types'
import { tauriCall } from './tauri-bridge'
import { decodedActionSchema, sighashResultSchema } from './ipc-schemas'

export type SighashResult = {
	sighashHex: string
	seqno: string
}

export type DecodedAction =
	| { kind: 'multisig_update'; role: string; addKeys: string[]; removeKeys: string[]; newThreshold: number }
	| { kind: 'vk_update'; authority: string; typeId: number; conditionHex: string }
	| { kind: 'safe_harbor_address_update'; addressHex: string; address: string }
	| { kind: 'defcon_1' }
	| { kind: 'defcon_3' }
	| { kind: 'cancel'; targetUpdateId: number; targetActionHex: string }
	| { kind: 'unknown'; rawHex: string }

export function decodeActionHex(actionHex: string): Promise<ApiResult<DecodedAction>> {
	return tauriCall<DecodedAction>('decode_action_hex', { actionHex }, decodedActionSchema)
}

export function computeSighash(seqno: string, actionHex: string): Promise<ApiResult<SighashResult>> {
	return tauriCall('compute_sighash', { seqno, actionHex }, sighashResultSchema)
}

/**
 * Canonical SPS-65 signing message (the exact text the device signs) for an action.
 * Used to show what the connected device displays: Trezor renders this text; Ledger
 * renders its SHA-256 ("Message hash"). The BIP-137 sighash never appears on-device.
 */
export function renderSigningMessage(seqno: string, actionHex: string): Promise<ApiResult<string>> {
	return tauriCall('render_signing_message', { seqno, actionHex }, z.string())
}

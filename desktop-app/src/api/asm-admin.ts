import { z } from 'zod'
import type { AsmAdminCommands, AsmOverview, AsmSync } from '@/types/asm-admin'
import { broadcastFailureSchema } from './ipc-schemas'
import { tauriCall } from './tauri-bridge'

const sequenceNumber = z.string().refine((value) => /^\d+$/.test(value) && BigInt(value) <= 18446744073709551615n)
const pair = z.object({ commitTxid: z.string(), revealTxid: z.string() })
const overview: z.ZodType<AsmOverview> = z.object({
	asmHeight: z.number(),
	signers: z.array(z.string()),
	bundles: z.array(
		z.object({
			bundleId: z.string(),
			authority: z.enum(['strata_admin', 'sequencer_manager', 'alpen_admin', 'security_council']),
			seqNo: sequenceNumber,
			actionHex: z.string(),
			title: z.string(),
			actionType: z.enum([
				'multisig_update',
				'council_signer_update',
				'vk_update',
				'operator_set_update',
				'sequencer_key_update',
				'safe_harbor_address_update',
				'defcon_1',
				'defcon_3',
				'cancel',
			]),
			status: z.enum([
				'pending',
				'approved',
				'awaiting_enactment',
				'expired',
				'enacted',
				'canceled',
				'superseded',
				'outcome_unknown',
			]),
			signedBy: z.array(z.string()),
			threshold: z.number(),
			createdAtUnixSeconds: z.number(),
			expiresAtUnixSeconds: z.number(),
			activationHeight: z.number().nullable(),
			updateIdInQueue: z.number().nullable(),
			isCancelable: z.boolean(),
			cancelBundleId: z.string().nullable(),
			target: z.object({ updateId: z.number(), actionHex: z.string(), queued: z.boolean() }).nullable(),
			ownSends: z.array(pair.extend({ failure: broadcastFailureSchema.optional() })),
		}),
	),
})
const sync: z.ZodType<AsmSync> = z.object({
	syncError: z.object({ code: z.enum(['signed_out', 'failed']), message: z.string() }).nullable(),
	refused: z.array(
		z.object({ direction: z.enum(['download', 'upload']), bundleId: z.string().nullable(), reason: z.string() }),
	),
})

type Command = keyof AsmAdminCommands
const responses: { [Name in Command]: z.ZodType<AsmAdminCommands[Name]['output']> } = {
	asm_admin_overview: overview,
	asm_admin_sync: sync,
	asm_admin_next_seq_no: sequenceNumber,
	asm_admin_create: z.string(),
	asm_admin_sign: z.string(),
	asm_admin_cancel: z.string(),
	asm_admin_export_bundle: z.string(),
	asm_admin_import_bundle: z.object({
		bundleId: z.string(),
		leftOut: z.array(z.object({ bundleId: z.string(), signerPubkey: z.string(), reason: z.string() })),
	}),
	asm_admin_prepare_cancel: z.object({ seqNo: sequenceNumber, actionHex: z.string() }),
	asm_admin_prepare_send: z.object({
		bundleId: z.string(),
		feeRateSatPerKvb: z.number(),
		commitAddress: z.string(),
		commitAmountSats: z.number(),
		commitVbytes: z.number(),
		commitFeeSats: z.number(),
		revealVbytes: z.number(),
		revealFeeSats: z.number(),
	}),
	asm_admin_send: pair,
}

export function asmAdmin<Name extends Command>(name: Name, input: AsmAdminCommands[Name]['input']) {
	return tauriCall<AsmAdminCommands[Name]['output']>(name, input, responses[name])
}

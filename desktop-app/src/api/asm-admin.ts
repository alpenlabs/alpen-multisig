import { z } from 'zod'
import type { AsmAdminCommands, AsmOverview, AsmSync } from '@/types/asm-admin'
import { broadcastFailureSchema } from './ipc-schemas'
import { tauriCall } from './tauri-bridge'

const sequenceNumber = z.string().refine((value) => /^\d+$/.test(value) && BigInt(value) <= 18446744073709551615n)
const delivery = z.discriminatedUnion('status', [
	z.object({ status: z.literal('mined'), height: z.number() }),
	z.object({ status: z.enum(['mempool', 'missing']) }),
	z.object({ status: z.enum(['unknown', 'refused']), reason: z.string() }),
])
const ownSend = z.object({
	commitTxid: z.string(),
	revealTxid: z.string(),
	childTxid: z.string().nullable(),
	commit: delivery,
	reveal: delivery,
	child: delivery,
	packageRefused: z.boolean(),
	checkedAtUnixSeconds: z.number(),
	canRaise: z.boolean(),
	saveBundle: z.boolean(),
	failure: broadcastFailureSchema.optional(),
})
const updateType = z.enum([
	'multisig_update',
	'council_signer_update',
	'vk_update',
	'operator_set_update',
	'sequencer_key_update',
	'safe_harbor_address_update',
	'defcon_1',
	'defcon_3',
])
const overview: z.ZodType<AsmOverview> = z.object({
	asmHeight: z.number(),
	unknownUpdates: z.array(
		z.object({
			updateId: z.number(),
			actionHex: z.string(),
			actionType: updateType,
			details: z.string().optional(),
			title: z.string(),
			activationHeight: z.number(),
			isCancelable: z.boolean(),
			cancelBundleId: z.string().nullable(),
		}),
	),
	signers: z.array(z.string()),
	bundles: z.array(
		z.object({
			bundleId: z.string(),
			authority: z.enum(['strata_admin', 'sequencer_manager', 'alpen_admin', 'security_council']),
			seqNo: sequenceNumber,
			actionHex: z.string(),
			title: z.string(),
			actionType: z.union([updateType, z.literal('cancel')]),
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
			target: z
				.object({ title: z.string(), updateId: z.number(), actionHex: z.string(), queued: z.boolean() })
				.nullable(),
			canSend: z.boolean(),
			sendUnavailable: z.string().optional(),
			ownSends: z.array(ownSend),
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
		childVbytes: z.number(),
		childFeeSats: z.number(),
		totalFeeSats: z.number(),
	}),
	asm_admin_send: ownSend,
	asm_admin_prepare_raise_fee: z.object({
		bundleId: z.string(),
		revealTxid: z.string(),
		previousChildTxid: z.string().nullable(),
		feeRateSatPerKvb: z.number(),
		previousFeeSats: z.number(),
		minimumFeeSats: z.number(),
		childFeeSats: z.number(),
		childVbytes: z.number(),
		inputCount: z.number(),
		addsCoins: z.boolean(),
		outputSats: z.number(),
		commitMined: z.boolean(),
	}),
	asm_admin_raise_fee: ownSend,
}

export function asmAdmin<Name extends Command>(name: Name, input: AsmAdminCommands[Name]['input']) {
	return tauriCall<AsmAdminCommands[Name]['output']>(name, input, responses[name])
}

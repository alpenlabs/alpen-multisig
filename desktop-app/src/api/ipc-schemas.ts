import { z } from 'zod'

export const broadcastFailureSchema = z.object({
	code: z.literal('broadcast_failed'),
	message: z.string(),
	commitTxHex: z.string().min(1),
	revealTxHex: z.string().min(1),
	childTxHex: z.string().min(1),
})

// signing.ts schemas
export const sighashResultSchema = z.object({
	sighashHex: z.string(),
	seqno: z.string().regex(/^\d+$/),
})

export const decodedActionSchema = z.discriminatedUnion('kind', [
	z.object({
		kind: z.literal('multisig_update'),
		role: z.string(),
		/** Admin IDs on the chain's network, as are `removeKeys`. */
		addKeys: z.array(z.string()),
		removeKeys: z.array(z.string()),
		newThreshold: z.number(),
	}),
	z.object({
		kind: z.literal('vk_update'),
		authority: z.string(),
		typeId: z.number(),
		conditionHex: z.string(),
	}),
	// `address` is rendered with the process's active network; `addressHex` is the BOSD
	// descriptor, which is what the device displays and therefore what a signer compares.
	z.object({
		kind: z.literal('safe_harbor_address_update'),
		addressHex: z.string(),
		address: z.string(),
	}),
	z.object({ kind: z.literal('defcon_1') }),
	z.object({ kind: z.literal('defcon_3') }),
	z.object({ kind: z.literal('cancel'), targetUpdateId: z.number(), targetActionHex: z.string() }),
	z.object({ kind: z.literal('unknown'), rawHex: z.string() }),
])

// orchestrator-auth.ts raw schemas (Tauri emits snake_case for these commands)
export const rawOrchestratorAuthChallengeSchema = z.object({
	challenge_id: z.string(),
	challenge_hex: z.string(),
	challenge_message: z.string(),
})

export const rawOrchestratorAuthSessionSchema = z
	.object({
		session_id: z.string(),
		authority: z.string(),
		signer_pubkey: z.string(),
		expires_at_unix_ms: z.number(),
	})
	.strict()

// admin-id.ts schemas
/** Admin ID per signer key (lowercase hex, no `0x`); keys that are not valid compressed keys are absent. */
export const adminIdsSchema = z.record(z.string(), z.string())

// asm-state.ts schemas
export const multisigConfigSchema = z.object({
	/** Admin IDs on the chain's network, in the ASM's canonical order. */
	signers: z.array(z.string()),
	threshold: z.number(),
})

export const currentVkSchema = z.object({
	typeId: z.number(),
	typeName: z.string(),
	conditionHex: z.string(),
})

// Zod strips what it does not declare, so a field added on the Rust side alone would vanish here
// in silence. `addressHex` is the BOSD descriptor the device displays; `address` is the same
// destination rendered for the active network, and is empty when that could not be resolved.
export const safeHarborStatusSchema = z.object({
	activated: z.boolean(),
	addressHex: z.string(),
	address: z.string(),
})

export const authorityMembershipsSchema = z.record(z.string(), z.boolean())

// action-builder.ts schema
export const buildActionHexResponseSchema = z.object({
	actionHex: z.string(),
})

// admin-wallet capability DTO — evolved from bare-bool to {canSign, signerKind, reason?}
export const signerKindSchema = z.enum(['hardware', 'mnemonic', 'none'])

/** Normalizes backend device labels and legacy values to the FE capability union. */
export function normalizeCapabilitySignerKind(raw: string): z.infer<typeof signerKindSchema> {
	if (raw === 'trezor' || raw === 'ledger' || raw === 'hardware') {
		return 'hardware'
	}
	if (raw === 'mnemonic') {
		return 'mnemonic'
	}
	return 'none'
}

/** Specific connected HW device for verify-on-device dispatch, or null for software/none. */
export const hwDeviceTypeSchema = z.enum(['trezor', 'ledger'])

/** Normalizes the backend device token to the verify-dispatch union (null when not HW). */
export function normalizeHwDeviceType(raw: string | null | undefined): 'trezor' | 'ledger' | null {
	return raw === 'trezor' || raw === 'ledger' ? raw : null
}

export const adminWalletCapabilitySchema = z.union([
	z
		.object({
			canSign: z.boolean(),
			signerKind: z.string(),
			reason: z.string().nullish(),
			deviceType: z.string().nullish(),
			network: z.string().nullish(),
			adminWalletAccountPath: z.string().nullish(),
		})
		.transform((d) => ({
			canSign: d.canSign,
			signerKind: normalizeCapabilitySignerKind(d.signerKind),
			reason: d.reason ?? undefined,
			deviceType: normalizeHwDeviceType(d.deviceType),
			network: d.network ?? 'regtest',
			adminWalletAccountPath: d.adminWalletAccountPath ?? null,
		})),
	z.boolean().transform((b) => ({
		canSign: b,
		signerKind: 'none' as const,
		reason: undefined,
		deviceType: null,
		network: 'regtest',
		adminWalletAccountPath: null,
	})),
])

// node-config.ts schemas
export const connectionModeSchema = z.enum(['local', 'trusted', 'custom'])

export const nodeConfigSchema = z.object({
	mode: connectionModeSchema,
	customStrataRpcUrl: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	customBtcRpcUrl: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	customBtcRpcUser: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	customBtcRpcPass: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	payoutSignersPath: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	customElectrumUrl: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
	customOrchestratorUrl: z
		.string()
		.nullish()
		.transform((v) => v ?? undefined),
})

export const localNodeStatusSchema = z.object({
	strataReachable: z.boolean(),
	btcReachable: z.boolean(),
	electrumReachable: z.boolean(),
	orchestratorReachable: z.boolean(),
	strataUrl: z.string(),
	btcUrl: z.string(),
	electrumUrl: z.string(),
	orchestratorUrl: z.string(),
})

const feePresetSchema = z.object({
	satPerKvb: z.number(),
	targetBlocks: z.number(),
	marginPct: z.number(),
})

export const feeRatesSchema = z.object({
	fast: feePresetSchema,
	medium: feePresetSchema,
	slow: feePresetSchema,
	minRelaySatPerKvb: z.number(),
	maxSatPerKvb: z.number(),
	source: z.enum(['node', 'electrum', 'cached', 'fallback']),
	estimatedAtMs: z.number(),
})

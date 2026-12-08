import { parseSequenceNumber } from '@/lib/sequence-number'
import { z } from 'zod'

import { AuthRole } from '@/types/auth-role'

/** Reusable schema combinator: accepts null or undefined, transforms to undefined. */
function nullishToUndefined<T extends z.ZodType>(schema: T) {
	return schema.nullish().transform((v) => v ?? undefined)
}

/** Reusable schema combinator: accepts null or undefined, transforms to null. */
function nullishToNull<T extends z.ZodType>(schema: T) {
	return schema.nullish().transform((v) => v ?? null)
}

/**
 * Every `actionType` the Rust side emits. Closed on purpose: an unregistered value fails the parse
 * of the whole proposal list, which is louder than an unknown row. `ActionType` derives from it.
 */
export const PROPOSAL_ACTION_TYPES = [
	'multisig_update',
	'vk_update',
	'operator_set_update',
	'sequencer_key_update',
	'council_signer_update',
	'safe_harbor_address_update',
	'defcon_1',
	'defcon_3',
	'cancel',
	'unknown',
] as const

export const proposalStatusSchema = z.enum(['pending', 'approved', 'enacted', 'canceled', 'expired', 'superseded'])

export const broadcastStatusSchema = z.enum([
	'idle',
	'commit_broadcasted',
	'commit_confirmed',
	'reveal_broadcasted',
	'reveal_confirmed',
	'failed',
])

const cancelProposalSummarySchema = z.object({
	actionId: z.string(),
	status: proposalStatusSchema,
	signatures: z.array(
		z.object({
			signerPubkey: z.string(),
			signatureHex: z.string(),
		}),
	),
	requiredSignatures: z.number(),
})

export const chainStateSchema = z.enum([
	'open',
	'too_early',
	'queued',
	'stale_signatures',
	'sequence_number_used',
	'unknown',
	'target_not_queued',
])

export const proposalSchema = z
	.object({
		actionId: z.string(),
		chainState: z
			.object({ kind: chainStateSchema })
			.nullish()
			.transform((state) => state?.kind),
		provisionalStatus: nullishToUndefined(z.enum(['enacted', 'canceled', 'expired', 'superseded'])),
		seqNo: z.union([z.int().nonnegative(), z.string()]).refine((value) => parseSequenceNumber(value) !== null),
		authority: z.string(),
		status: proposalStatusSchema,
		requiredSignatures: z.number(),
		actionHex: z.string(),
		// Without this the field is stripped on the way in and the title silently disappears.
		title: z.string().nullable().default(null),
		actionType: z.enum(PROPOSAL_ACTION_TYPES),
		signatures: z.array(
			z.object({
				signerPubkey: z.string(),
				signatureHex: z.string(),
			}),
		),
		broadcastStatus: broadcastStatusSchema,
		// Tauri/serde emits null for Option::None — .optional() alone rejects null (P-008).
		commitTxid: nullishToUndefined(z.string()),
		revealTxid: nullishToUndefined(z.string()),
		broadcastError: nullishToUndefined(z.string()),
		targetActionId: nullishToNull(z.string()),
		activationHeight: nullishToNull(z.number()),
		updateIdInQueue: nullishToNull(z.number()),
		cancelProposal: nullishToNull(cancelProposalSummarySchema),
		isCancelable: z.boolean(),
		// Absent from an older backend: stay in flight rather than offer a send it would refuse.
		broadcastClaimStale: z.boolean().default(false),
		createdAtMs: z.number(),
		updatedAtMs: z.number(),
		// Absent from an older backend: no countdown rather than one against a guessed window (#551).
		expiresAtMs: nullishToNull(z.number()),
		// `null` from an older backend: no pairs listed, and no second pair offered (#605).
		broadcastAttempts: nullishToNull(
			z.array(
				z.object({
					broadcasterPubkey: nullishToNull(z.string()),
					commitTxid: z.string(),
					revealTxid: z.string(),
					createdAtMs: z.number(),
				}),
			),
		),
	})
	.transform((p) => ({
		...p,
		kind: p.targetActionId !== null && p.actionType === 'cancel' ? ('cancel' as const) : ('update' as const),
	}))

export const authRoleSchema = z.nativeEnum(AuthRole)

export const authChallengeSchema = z.object({
	challengeId: z.string(),
	challengeHex: z.string(),
	challengeMessage: z.string(),
	nonceHex: z.string(),
	domain: z.string(),
	role: authRoleSchema,
	issuedAtUnixMs: z.number(),
	expiresAtUnixMs: z.number(),
	sessionId: z.string(),
})

export const authSessionSchema = z.object({
	role: authRoleSchema,
	signerPubkeyHex: z.string(),
	authenticatedAtUnixMs: z.number(),
	expiresAtUnixMs: z.number(),
	membershipFetchedAtUnixMs: z.number(),
})

export const authSessionResultSchema = z.object({
	authenticated: z.boolean(),
	session: nullishToNull(authSessionSchema),
})

export const broadcastResultSchema = z.object({
	actionId: z.string(),
	proposalStatus: proposalStatusSchema,
	broadcastStatus: broadcastStatusSchema,
	commitTxid: nullishToUndefined(z.string()),
	revealTxid: nullishToUndefined(z.string()),
})

// signing.ts schemas
export const sighashResultSchema = z.object({
	sighashHex: z.string(),
	seqno: z.union([z.int().nonnegative(), z.string().regex(/^\d{1,20}$/)]),
})

export const verifyResultSchema = z.object({
	valid: z.boolean(),
	signaturesVerified: z.number(),
	thresholdRequired: z.number(),
})

export const signatureResultSchema = z.object({
	publicKeyHex: z.string(),
	signatureHex: z.string(),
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
	revealVbytes: z.number(),
	commitVbytesEstimate: z.number(),
	commitDustSats: z.number(),
})

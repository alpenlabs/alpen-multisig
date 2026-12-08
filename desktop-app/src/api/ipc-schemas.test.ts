import assert from 'node:assert/strict'
import { proposalSchema } from './ipc-schemas.ts'

const proposalWithNullBroadcastFields = {
	actionId: 'test-action-id',
	seqNo: 1,
	authority: 'strata_admin',
	status: 'pending',
	requiredSignatures: 2,
	actionHex: '0x01',
	actionType: 'multisig_update',
	signatures: [],
	broadcastStatus: 'idle',
	commitTxid: null,
	revealTxid: null,
	broadcastError: null,
	isCancelable: false,
	createdAtMs: 1000000,
	updatedAtMs: 1000000,
	expiresAtMs: 2000000,
}

for (const seqNo of [Number.MAX_SAFE_INTEGER, '9007199254740992', '18446744073709551615']) {
	assert.equal(proposalSchema.parse({ ...proposalWithNullBroadcastFields, seqNo }).seqNo, seqNo)
}
for (const seqNo of [Number.MAX_SAFE_INTEGER + 1, '18446744073709551616', '-1']) {
	assert.equal(proposalSchema.safeParse({ ...proposalWithNullBroadcastFields, seqNo }).success, false)
}

const parsed = proposalSchema.safeParse(proposalWithNullBroadcastFields)
assert.equal(parsed.success, true, `expected parse success, got: ${parsed.success ? '' : parsed.error.message}`)
if (parsed.success) {
	assert.equal(parsed.data.commitTxid, undefined)
	assert.equal(parsed.data.revealTxid, undefined)
	assert.equal(parsed.data.broadcastError, undefined)
	// A payload without the verdict must stay in flight, never offer a send the backend refuses.
	assert.equal(parsed.data.broadcastClaimStale, false)
}

// The verdict survives the schema: zod strips unknown keys, and a stripped flag would
// hide Send on a claim the backend already takes again.
const staleClaim = proposalSchema.parse({
	...proposalWithNullBroadcastFields,
	broadcastStatus: 'commit_broadcasted',
	broadcastClaimStale: true,
})
assert.equal(staleClaim.broadcastClaimStale, true)

// The expiry is the backend's (#551): served as is, and `null` when a backend predates the field,
// so no countdown is drawn against a window the desktop would have to guess.
assert.equal(proposalSchema.parse(proposalWithNullBroadcastFields).expiresAtMs, 2000000)
const withoutExpiry: Record<string, unknown> = { ...proposalWithNullBroadcastFields }
delete withoutExpiry.expiresAtMs
assert.equal(proposalSchema.parse(withoutExpiry).expiresAtMs, null)

// Every pair sent for the proposal survives the schema (#605); an older backend sends no list.
assert.equal(proposalSchema.parse(proposalWithNullBroadcastFields).broadcastAttempts, null)
assert.deepEqual(
	proposalSchema.parse({ ...proposalWithNullBroadcastFields, broadcastAttempts: [] }).broadcastAttempts,
	[],
)
const pair = { broadcasterPubkey: null, commitTxid: 'c'.repeat(64), revealTxid: 'r'.repeat(64), createdAtMs: 1 }
assert.deepEqual(
	proposalSchema.parse({ ...proposalWithNullBroadcastFields, broadcastAttempts: [pair] }).broadcastAttempts,
	[pair],
)

import { AuthRole } from '../types/auth-role.ts'
import { authChallengeSchema, authSessionSchema } from './ipc-schemas.ts'

const challenge = {
	challengeId: 'c1',
	challengeHex: 'aa',
	challengeMessage: 'Strata Session Authentication v1 | Role: strata_admin | Challenge: aa',
	nonceHex: 'bb',
	domain: 'alpen-multisig',
	role: 'strata_administrator',
	issuedAtUnixMs: 1,
	expiresAtUnixMs: 2,
	sessionId: 's1',
}
const challengeParsed = authChallengeSchema.safeParse(challenge)
assert.equal(challengeParsed.success, true)
if (challengeParsed.success) {
	assert.equal(challengeParsed.data.role, AuthRole.StrataAdministrator)
}

const session = {
	role: 'strata_administrator',
	signerPubkeyHex: '02' + '00'.repeat(32),
	authenticatedAtUnixMs: 1,
	expiresAtUnixMs: 2,
	membershipFetchedAtUnixMs: 1,
}
const sessionParsed = authSessionSchema.safeParse(session)
assert.equal(sessionParsed.success, true)
if (sessionParsed.success) {
	assert.equal(sessionParsed.data.role, AuthRole.StrataAdministrator)
}

console.log('ipc-schemas: proposal null Option fields OK')
console.log('ipc-schemas: auth schemas OK')

import {
	sighashResultSchema,
	verifyResultSchema,
	signatureResultSchema,
	decodedActionSchema,
	rawOrchestratorAuthChallengeSchema,
	rawOrchestratorAuthSessionSchema,
	multisigConfigSchema,
	authorityMembershipsSchema,
	buildActionHexResponseSchema,
} from './ipc-schemas.ts'

// signing schemas
const sighash = sighashResultSchema.safeParse({ sighashHex: 'aabb', seqno: 1 })
assert.equal(sighash.success, true)

const verify = verifyResultSchema.safeParse({ valid: true, signaturesVerified: 2, thresholdRequired: 2 })
assert.equal(verify.success, true)

const sig = signatureResultSchema.safeParse({ publicKeyHex: '02aa', signatureHex: 'cc' })
assert.equal(sig.success, true)

const actionMultisig = decodedActionSchema.safeParse({
	kind: 'multisig_update',
	role: 'strata_admin',
	addKeys: ['02aa'],
	removeKeys: [],
	newThreshold: 2,
})
assert.equal(actionMultisig.success, true)

const actionUnknown = decodedActionSchema.safeParse({ kind: 'unknown', rawHex: 'deadbeef' })
assert.equal(actionUnknown.success, true)

const actionVk = decodedActionSchema.safeParse({
	kind: 'vk_update',
	authority: 'strata_admin',
	typeId: 1,
	conditionHex: '',
})
assert.equal(actionVk.success, true)

// orchestrator-auth raw schemas (snake_case from Tauri)
const rawChallenge = rawOrchestratorAuthChallengeSchema.safeParse({
	challenge_id: 'c1',
	challenge_hex: 'aa',
	challenge_message: 'Sign this message',
})
assert.equal(rawChallenge.success, true)

const rawSession = rawOrchestratorAuthSessionSchema.safeParse({
	session_id: 'opaque-session-id',
	authority: 'strata_admin',
	signer_pubkey: '02aa',
	expires_at_unix_ms: 9999,
})
assert.equal(rawSession.success, true)
const rawSessionWithToken = rawOrchestratorAuthSessionSchema.safeParse({
	session_id: 'opaque-session-id',
	token: 'secret-token',
	authority: 'strata_admin',
	signer_pubkey: '02aa',
	expires_at_unix_ms: 9999,
})
assert.equal(rawSessionWithToken.success, false)

// asm-state schemas
const config = multisigConfigSchema.safeParse({ signers: ['02aa', '02bb'], threshold: 2 })
assert.equal(config.success, true)

const memberships = authorityMembershipsSchema.safeParse({ strata_admin: true, sequencer_manager: false })
assert.equal(memberships.success, true)

// action-builder schema
const buildResp = buildActionHexResponseSchema.safeParse({ actionHex: 'deadbeef' })
assert.equal(buildResp.success, true)

console.log('ipc-schemas: signing schemas OK')
console.log('ipc-schemas: orchestrator-auth raw schemas OK')
console.log('ipc-schemas: asm-state schemas OK')
console.log('ipc-schemas: action-builder schema OK')

// P-023: ApiResult type carries errorCode on failure
// Verified by TypeScript compilation: ApiResult<T> now includes errorCode?: string
// tauriCall sets errorCode: 'ipc_schema_mismatch' on Zod parse failure (branch in tauri-bridge.ts)
import type { ApiResult } from '../types/index.ts'
const _typeCheck: ApiResult<number> = { ok: false, error: 'test', errorCode: 'ipc_schema_mismatch' }
assert.equal(_typeCheck.ok, false)
if (!_typeCheck.ok) {
	assert.equal(_typeCheck.errorCode, 'ipc_schema_mismatch')
}

console.log('ipc-schemas: P-023 errorCode field on ApiResult OK')

// Security Council: both IPC boundaries accept every council action type. Each is a closed schema,
// so an unregistered value is a parse error rather than an unknown-action fallback — and for
// `actionType` that empties the whole list, because `listProposals` parses
// `z.array(proposalSchema)`.
for (const actionType of ['defcon_1', 'defcon_3', 'council_signer_update', 'safe_harbor_address_update'] as const) {
	assert.equal(
		proposalSchema.safeParse({ ...proposalWithNullBroadcastFields, actionType }).success,
		true,
		`proposalSchema must accept actionType ${actionType}`,
	)
}

// A council rotation decodes as an ordinary `multisig_update` (its role says which), so it has no
// decoded kind of its own.
for (const decoded of [
	{ kind: 'defcon_1' },
	{ kind: 'defcon_3' },
	{ kind: 'safe_harbor_address_update', addressHex: '04' + '79'.repeat(32), address: 'bcrt1p' },
	{ kind: 'cancel', targetUpdateId: 7, targetActionHex: 'ab' },
]) {
	assert.equal(decodedActionSchema.safeParse(decoded).success, true, `decodedActionSchema must accept ${decoded.kind}`)
}

console.log('ipc-schemas: Security Council boundaries OK')

const withoutCancelable = { ...proposalWithNullBroadcastFields }
delete (withoutCancelable as { isCancelable?: boolean }).isCancelable
assert.equal(proposalSchema.safeParse(withoutCancelable).success, false, 'proposalSchema must require isCancelable')

console.log('ipc-schemas: isCancelable field OK')

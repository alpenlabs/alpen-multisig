import assert from 'node:assert/strict'
import {
	sighashResultSchema,
	decodedActionSchema,
	rawOrchestratorAuthChallengeSchema,
	rawOrchestratorAuthSessionSchema,
	multisigConfigSchema,
	authorityMembershipsSchema,
	buildActionHexResponseSchema,
} from './ipc-schemas.ts'

// signing schemas
const sighash = sighashResultSchema.safeParse({ sighashHex: 'aabb', seqno: '18446744073709551615' })
assert.equal(sighash.success, true)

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

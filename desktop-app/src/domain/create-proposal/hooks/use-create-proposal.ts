import { useCallback, useEffect, useState } from 'react'
import { getCurrentOperators, getCurrentVk } from '@/api/asm-state'
import type { CurrentVk } from '@/api/asm-state'
import {
	buildAdminMultisigUpdateHex,
	buildDefconActionHex,
	buildOperatorSetUpdateHex,
	buildSafeHarborAddressUpdateHex,
	buildSequencerKeyUpdateHex,
	buildVkUpdateHex,
	type BuildActionHexResponse,
} from '@/api/action-builder'
import { authorityFromRole } from '@/api/orchestrator-auth'
import { asmAdmin } from '@/api/asm-admin'
import { useAsm } from '@/hooks/use-asm'
import { assertWalletPubkeyBinding } from '@/domain/sign-proposal/wallet-binding'
import { computeSighash } from '@/api/signing'
import { useSession } from '@/hooks/use-session'
import { useWalletSession } from '@/hooks/use-wallet-session'
import { normalizePubkey } from '@/lib/pubkey'
import { VK_PREDICATE_TYPE_IDS, type CreateProposalFormValues } from '../model/create-proposal.schema'
import type { ProposalPreview } from '../model/create-proposal.types'
import { multisigTargetAuthority } from '../model/multisig-target'
import type { ApiResult } from '@/types'

/** Every builder answers the same shape; a failure here must reach the signer, never a blank hex. */
function unwrapActionHex(result: ApiResult<BuildActionHexResponse>): string {
	if (!result.ok) throw new Error(result.error)
	return result.data.actionHex
}

export function useCreateProposal() {
	const { authority, signerPubkey, refresh } = useAsm()
	const { adapter } = useWalletSession()
	const { selectedRole } = useSession()

	const [sequenceError, setSequenceError] = useState<string | null>(null)
	const [nextSeqNo, setNextSeqNo] = useState<string | null>(null)
	const [isLoadingSeqNo, setIsLoadingSeqNo] = useState(true)
	const [currentVk, setCurrentVk] = useState<CurrentVk | null>(null)
	const [isLoadingCurrentVk, setIsLoadingCurrentVk] = useState(true)
	const [currentOperators, setCurrentOperators] = useState<string[]>([])
	const [isLoadingOperators, setIsLoadingOperators] = useState(true)
	const [isSubmitting, setIsSubmitting] = useState(false)
	const [error, setError] = useState<string | null>(null)

	// Stable, because the form subscribes to its own changes with it — see the form's effect. A
	// rejected preview or submit is a verdict about the values it was given, so it stops being
	// about anything the moment those values change.
	const clearError = useCallback(() => setError(null), [])
	const [createdProposal, setCreatedProposal] = useState<string | null>(null)

	async function buildActionHex(formData: CreateProposalFormValues): Promise<string> {
		const sessionAuthority = authorityFromRole(selectedRole)
		if (sessionAuthority === 'payout_admin') {
			throw new Error('Payout Administrator cannot create ASM proposals')
		}

		// Exhaustive on purpose. This used to be an `if` chain whose final `else` built a VK update,
		// so a missing arm did not fail to compile and did not fail loudly — it made the signer sign
		// a vk_update sighash under another action's form. The `never` below is that tripwire.
		switch (formData.actionType) {
			// Byte-for-byte the same payload shape; only `role` differs, and it is derived from the
			// action rather than chosen (Constraint 2), so the council's rotation cannot drift from
			// the administrator's in how it is built.
			case 'signer_update':
			case 'council_signer_update': {
				const threshold = Number(formData.threshold)
				if (!Number.isInteger(threshold) || threshold < 1 || threshold > 255) {
					throw new Error('Threshold must be an integer between 1 and 255')
				}
				return unwrapActionHex(
					await buildAdminMultisigUpdateHex({
						role: multisigTargetAuthority(formData.actionType, sessionAuthority),
						// Admin IDs; Rust checks the checksum and the network.
						addKeys: formData.keysToAdd.map((row) => row.value.trim()).filter((k) => k.length > 0),
						removeKeys: formData.keysToRemove.map((row) => row.value.trim()).filter((k) => k.length > 0),
						newThreshold: threshold,
					}),
				)
			}
			// The address, not the descriptor: the conversion is Rust's, and so is the network check.
			case 'safe_harbor_address_update':
				return unwrapActionHex(await buildSafeHarborAddressUpdateHex({ address: formData.newSafeHarborAddress.trim() }))
			case 'sequencer_key_update':
				return unwrapActionHex(
					await buildSequencerKeyUpdateHex({ newPubKey: normalizePubkey(formData.newSequencerKeyHex) }),
				)
			case 'defcon_1':
			case 'defcon_3':
				return unwrapActionHex(await buildDefconActionHex(formData.actionType))
			case 'operator_set_update':
				return unwrapActionHex(
					await buildOperatorSetUpdateHex({
						addOperatorKeys: formData.operatorsToAdd.map((r) => r.value.trim()).filter((k) => k.length > 0),
						removeOperatorIndices: formData.operatorIndicesToRemove
							.map((r) => r.value.trim())
							.filter((v) => v.length > 0)
							.map(Number),
					}),
				)
			case 'vk_update':
				return unwrapActionHex(
					await buildVkUpdateHex({
						authority: sessionAuthority,
						typeId: VK_PREDICATE_TYPE_IDS[formData.vkTypeId],
						conditionHex: formData.newVkHex.trim(),
					}),
				)
			default: {
				const unhandled: never = formData.actionType
				throw new Error(`No action builder for ${String(unhandled)}`)
			}
		}
	}

	useEffect(() => {
		let cancelled = false
		setIsLoadingSeqNo(true)
		asmAdmin('asm_admin_next_seq_no', { authority }).then((result) => {
			if (cancelled) return
			setIsLoadingSeqNo(false)
			if (result.ok) setNextSeqNo(result.data)
			else setSequenceError(result.error)
		})
		return () => {
			cancelled = true
		}
	}, [authority])

	useEffect(() => {
		let cancelled = false
		// The current-VK RPC only exposes the OL STF predicate (Strata Admin's VK).
		// For Alpen Admin (EE STF VK), no on-chain lookup is available yet, so the
		// form falls back to its "could not load" state.
		if (authorityFromRole(selectedRole) !== 'strata_admin') {
			setIsLoadingCurrentVk(false)
			setCurrentVk(null)
			return
		}
		setIsLoadingCurrentVk(true)
		getCurrentVk().then((result) => {
			if (cancelled) return
			setIsLoadingCurrentVk(false)
			if (result.ok) setCurrentVk(result.data)
		})
		return () => {
			cancelled = true
		}
	}, [selectedRole])

	useEffect(() => {
		let cancelled = false
		setIsLoadingOperators(true)
		getCurrentOperators().then((result) => {
			if (cancelled) return
			setIsLoadingOperators(false)
			if (result.ok) setCurrentOperators(result.data)
		})
		return () => {
			cancelled = true
		}
	}, [])

	async function submitCreateProposal({ seqNo, actionHex }: ProposalPreview) {
		if (!signerPubkey) return

		setError(null)
		setIsSubmitting(true)
		try {
			const sighashResult = await computeSighash(seqNo, actionHex)
			if (!sighashResult.ok) throw new Error(sighashResult.error)

			const signature = await adapter.signSighash(sighashResult.data.sighashHex, { seqno: seqNo, actionHex })
			assertWalletPubkeyBinding(signerPubkey, signature.publicKeyHex)
			const result = await asmAdmin('asm_admin_create', {
				authority,
				seqNo,
				actionHex,
				signerPubkey,
				signatureHex: signature.signatureHex,
			})
			if (!result.ok) throw new Error(result.error)
			setCreatedProposal(result.data)
		} catch (error) {
			setError(String(error))
		} finally {
			setIsSubmitting(false)
			void refresh()
		}
	}

	async function computeProposalPreview(formData: CreateProposalFormValues): Promise<ProposalPreview | null> {
		setError(null)
		try {
			const seqNo = formData.seqNo.trim()
			const actionHex = await buildActionHex(formData)
			// The sighash is not shown and not carried: signing recomputes it. This call stays as a
			// pre-flight check, so a draft that cannot be signed fails here instead of after the
			// signer has already reviewed it and reached for their device.
			const sighashResult = await computeSighash(seqNo, actionHex)
			if (!sighashResult.ok) throw new Error(sighashResult.error)
			return { seqNo, actionHex }
		} catch (err) {
			setError(String(err))
			return null
		} finally {
			void refresh()
		}
	}

	return {
		sequenceError,
		nextSeqNo,
		isLoadingSeqNo,
		currentVk,
		isLoadingCurrentVk,
		currentOperators,
		isLoadingOperators,
		isSubmitting,
		error,
		createdProposal,
		computeProposalPreview,
		submitCreateProposal,
		clearError,
	}
}

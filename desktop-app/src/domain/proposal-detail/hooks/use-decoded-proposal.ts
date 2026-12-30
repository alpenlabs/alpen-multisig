import { useEffect, useState } from 'react'
import type { ApiResult } from '@/types'
import type { AsmBundle as Proposal } from '@/types/asm-admin'
import { getMultisigConfig, getSafeHarborStatus, type MultisigConfig } from '@/api/asm-state'
import { decodeActionHex, type DecodedAction } from '@/api/signing'
import {
	buildSafeHarborChange,
	type SafeHarborChange,
	type SafeHarborDestination,
} from '@/domain/safe-harbor-change/model/build-safe-harbor-change'
import { isVerifiedEnacted } from '@/lib/proposal-status'
import { multisigUpdateTargetAuthority } from '@/lib/multisig-update-target'
import {
	buildSignerSetChange,
	type SignerRow,
	type SignerSetChange,
} from '@/domain/signer-set-change/model/build-signer-set-change'
import { useAsm } from '@/hooks/use-asm'

export type { SignerRow, SignerSetChange }
export type { SafeHarborChange }

export type DecodedProposalData = {
	signerSetChange: SignerSetChange | null
	/**
	 * Where the bridge sweeps to, and where this proposal would send it instead. Null for every
	 * action that is not a safe harbor rotation, and also when the installed destination could not
	 * be read — see `buildSafeHarborChange`.
	 */
	safeHarborChange: SafeHarborChange | null
	safeHarborProposed: SafeHarborDestination | null
	/**
	 * The bridge's live safe harbor flag, read only where it is already being read: the same
	 * `getSafeHarborStatus` call the rotation's change table comes from. `false` everywhere else,
	 * which no consumer can mistake for a claim, since every one of them also asks whether the
	 * action is a rotation.
	 */
	safeHarborActivated: boolean
	allSigners: string[]
	isLoading: boolean
}

export const NOTHING_DECODED: DecodedProposalData = {
	signerSetChange: null,
	safeHarborChange: null,
	safeHarborProposed: null,
	safeHarborActivated: false,
	allSigners: [],
	isLoading: false,
}

type KeyedDecodedProposalData = DecodedProposalData & {
	proposalKey: string | null
}

/**
 * Builds the Before/After table from a decoded action and the config it should read against, or
 * suppresses it (returns `null`) rather than guess: a failed config read for the *target* falls back here too, never to
 * rendering against some other config.
 */
function buildTableOrNull(
	action: DecodedAction,
	configRes: ApiResult<MultisigConfig>,
	proposal: Proposal,
): SignerSetChange | null {
	if (!configRes.ok || action.kind !== 'multisig_update') return null

	return buildSignerSetChange({
		signers: configRes.data.signers,
		threshold: configRes.data.threshold,
		addKeys: action.addKeys,
		removeKeys: action.removeKeys,
		newThreshold: action.newThreshold,
		isEnacted: isVerifiedEnacted(proposal),
	})
}

export function useDecodedProposal(proposal: Proposal | null): DecodedProposalData {
	const { overview } = useAsm()
	const proposalKey = proposal === null ? null : `${proposal.bundleId}:${proposal.status}:${proposal.unverified}`
	const [decodedData, setDecodedData] = useState<KeyedDecodedProposalData>({
		...NOTHING_DECODED,
		proposalKey: null,
	})

	useEffect(() => {
		if (proposal === null) {
			setDecodedData({
				...NOTHING_DECODED,
				proposalKey: null,
			})
			return
		}

		let cancelled = false
		setDecodedData({
			...NOTHING_DECODED,
			proposalKey,
			isLoading: true,
		})

		void decodeActionHex(proposal.actionHex).then((actionRes) => {
			if (cancelled) return
			const target = actionRes.ok ? multisigUpdateTargetAuthority(actionRes.data) : null

			if (!actionRes.ok) {
				setDecodedData({
					...NOTHING_DECODED,
					proposalKey,
				})
				return
			}

			if (actionRes.data.kind === 'safe_harbor_address_update') {
				const proposed = {
					address: actionRes.data.address,
					addressHex: actionRes.data.addressHex,
				}
				void getSafeHarborStatus().then((harborRes) => {
					if (cancelled) return
					setDecodedData({
						...NOTHING_DECODED,
						proposalKey,
						safeHarborProposed: proposed,
						safeHarborActivated: harborRes.ok && harborRes.data.activated,
						safeHarborChange: buildSafeHarborChange({
							installed: harborRes.ok
								? { address: harborRes.data.address, addressHex: harborRes.data.addressHex }
								: null,
							proposed,
							isEnacted: isVerifiedEnacted(proposal),
						}),
					})
				})
				return
			}

			if (!target) {
				setDecodedData({ ...NOTHING_DECODED, proposalKey })
				return
			}
			const action = actionRes.data
			void getMultisigConfig(target).then((targetConfigRes) => {
				if (cancelled) return
				setDecodedData({
					...NOTHING_DECODED,
					proposalKey,
					signerSetChange: buildTableOrNull(action, targetConfigRes, proposal),
				})
			})
		})

		return () => {
			cancelled = true
		}
		// Re-run when proposal identity or status changes
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [proposal?.bundleId, proposal?.status, proposal?.unverified])

	// Effects run after paint. Keying the state makes the render immediately following a proposal
	// change return an empty loading view instead of exposing the previous proposal's signer data.
	if (decodedData.proposalKey !== proposalKey) {
		return {
			...NOTHING_DECODED,
			isLoading: proposal !== null,
		}
	}
	return { ...decodedData, allSigners: overview?.signers ?? [] }
}

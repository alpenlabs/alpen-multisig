import { proposalStatusSchema, broadcastStatusSchema } from '@/api/ipc-schemas'
import { parseSequenceNumber } from '@/lib/sequence-number'
import { buildCancelActionHex } from '@/api/action-builder'
import { getProposalState } from '@/api/asm-state'
import { allowsSigning, type AsmProposalState } from '@/lib/asm-proposal-state'
import { useEffect, useRef, useState } from 'react'
import type { ApiResult } from '@/types'
import { getMultisigConfig, getSafeHarborStatus, type MultisigConfig } from '@/api/asm-state'
import {
	broadcastManualProposal,
	prepareBroadcastManual,
	type BroadcastManualInput,
	type PrepareBroadcastResult,
} from '@/api/proposals'
import { computeSighash, decodeActionHex, type DecodedAction } from '@/api/signing'
import { deriveBroadcastError } from '@/domain/broadcast-proposal/model/broadcast-proposal'
import { actionTypeFromDecoded } from '@/domain/manual-proposal/model/action-type-from-decoded'
import { decodedActionAuthorizingAuthority } from '@/domain/manual-proposal/model/authorizing-authority'
import { multisigUpdateTargetAuthority } from '@/lib/multisig-update-target'
import { deviceSigningDisplay, type DeviceSigningDisplay } from '@/lib/device-signing-display'
import { useDeviceSigningMessage } from '@/hooks/use-device-signing-message'
import { manualSignBlockedReason } from '../model/manual-sign-blocked-reason'
import { buildSafeHarborChange } from '@/domain/safe-harbor-change/model/build-safe-harbor-change'
import { NOTHING_DECODED, type DecodedProposalData } from '@/domain/proposal-detail/hooks/use-decoded-proposal'
import { buildSignerSetChange, type SignerSetChange } from '@/domain/signer-set-change/model/build-signer-set-change'
import type {
	ManualBundleJson,
	ManualImportData,
	ManualImportErrors,
	ManualImportForm,
	ManualSignature,
	ManualStep,
} from '@/domain/manual-proposal/model/manual-proposal.types'
import type { PastedSignature } from '@/domain/proposal-detail/model/pasted-signature'
import { useSession } from '@/hooks/use-session'
import { adminIdsForPubkeys } from '@/api/admin-id'
import { includesAdminId } from '@/lib/admin-id'
import { normalizePubkey } from '@/lib/pubkey'

const AUTHORITIES = ['alpen_admin', 'strata_admin', 'sequencer_manager', 'security_council', 'payout_admin'] as const

function isValidHex(s: string): boolean {
	const clean = s.trim().replace(/^0x/i, '')
	return clean.length > 0 && clean.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(clean)
}

/**
 * True only when the wallet's key is known not to be in the role's set, which the ASM lists as Admin IDs. Unknown —
 * no wallet key, or its Admin ID not resolved — is not a refusal, as before.
 */
async function walletIsNotSigner(publicKeyHex: string | undefined, signers: readonly string[]): Promise<boolean> {
	if (!publicKeyHex) return false
	const result = await adminIdsForPubkeys([publicKeyHex])
	const adminId = result.ok ? result.data[normalizePubkey(publicKeyHex)] : undefined
	return adminId !== undefined && !includesAdminId(signers, adminId)
}

function normalizeHex(s: string): string {
	return s.trim().replace(/^0x/i, '').toLowerCase()
}

export type BroadcastPhase = 'idle' | 'preparing' | 'confirming' | 'broadcasting' | 'done' | 'error'

/**
 * The manual/imported bundle path has no `Proposal` and no `enacted` status to reconstruct
 * around — every bundle reviewed here is unsigned, pre-broadcast — so `buildSignerSetChange` is
 * always called with `isEnacted: false`. A failed config read for the target falls back to
 * suppression, matching `useDecodedProposal`: never render against some other config.
 */
function buildManualTableOrNull(
	action: Extract<DecodedAction, { kind: 'multisig_update' }>,
	configRes: ApiResult<MultisigConfig>,
): SignerSetChange | null {
	if (!configRes.ok) return null

	return buildSignerSetChange({
		signers: configRes.data.signers,
		threshold: configRes.data.threshold,
		addKeys: action.addKeys,
		removeKeys: action.removeKeys,
		newThreshold: action.newThreshold,
		isEnacted: false,
	})
}

/** `feeRateSatPerKvb === null` while fee presets load — the broadcast step stays blocked until ready. */
export function useManualProposal(initialBundle: ManualBundleJson | null, feeRateSatPerKvb: number | null) {
	const { adapter, wallet } = useSession()

	const [step, setStep] = useState<ManualStep>('import')

	// Step 1
	const [importForm, setImportForm] = useState<ManualImportForm>({ actionHex: '', seqNo: '', authority: '' })
	const [importErrors, setImportErrors] = useState<ManualImportErrors>({})
	const [isValidating, setIsValidating] = useState(false)
	const [importData, setImportData] = useState<ManualImportData | null>(null)

	// Step 2
	const [review, setReview] = useState<(DecodedProposalData & { bundle: ManualImportData }) | null>(null)
	const currentReview = review?.bundle === importData ? review : null
	const decodedData = currentReview ?? { ...NOTHING_DECODED, isLoading: importData !== null }
	const [localSignatures, setLocalSignatures] = useState<ManualSignature[]>([])
	const [requiredSignatures, setRequiredSignatures] = useState<number | null>(null)
	const [isSigning, setIsSigning] = useState(false)
	const [signError, setSignError] = useState<string | null>(null)

	// Step 3
	const [broadcastPhase, setBroadcastPhase] = useState<BroadcastPhase>('idle')
	const [broadcastBundle, setBroadcastBundle] = useState<PrepareBroadcastResult | null>(null)
	const [broadcastError, setBroadcastError] = useState<string | null>(null)
	const [commitTxid, setCommitTxid] = useState<string | null>(null)
	const [revealTxid, setRevealTxid] = useState<string | null>(null)

	const [observation, setObservation] = useState<{
		bundle: ManualImportData
		signatures: ManualSignature[]
		state: AsmProposalState
	} | null>(null)
	const chainState =
		observation?.bundle === importData && observation?.signatures === localSignatures ? observation.state : 'unknown'
	const storedThreshold = importData?.requiredSignatures ?? requiredSignatures ?? undefined

	useEffect(() => {
		if (!importData || (observation?.bundle === importData && observation.signatures === localSignatures)) return
		let active = true
		// If a bundle is imported, then show its ASM state before enabling Sign & Collect.
		void getProposalState(importData.actionHex, importData.seqNo, {
			signerKeys: localSignatures.map((signature) => signature.signerPubkey),
			requiredSignatures: storedThreshold,
		}).then((state) => {
			if (active) setObservation({ bundle: importData, signatures: localSignatures, state })
		})
		return () => {
			active = false
		}
	}, [importData, localSignatures, storedThreshold, observation])

	const distinctSignerCount = new Set(localSignatures.map((signature) => signature.signerPubkey.toLowerCase())).size
	const hasQuorum = requiredSignatures !== null && requiredSignatures <= distinctSignerCount

	// The Tauri layer answers a failed send with a structured error — `code`, a readable
	// `message` and, when no broadcaster could be reached, the signed commit and reveal
	// hex. This route used to print that JSON at the signer and drop the transactions
	// with it, which on the one path built for "the orchestrator is gone" is the worst
	// place to lose them (AC 15b).
	const broadcastErrorDetail = broadcastError === null ? null : deriveBroadcastError(broadcastError)

	// No device renders the SPS-65 sighash, so the offline flow also resolves what the device does
	// render (canonical message / its SHA-256) for the imported action — the signer has nothing else
	// to compare the device screen against on this path (#402). Resolved here rather than in the
	// component because this hook owns both `importData` and the session adapter.
	const { message: deviceMessage, messageHash: deviceMessageHash } = useDeviceSigningMessage(
		importData?.seqNo ?? null,
		importData?.actionHex ?? null,
	)
	const deviceDisplay: DeviceSigningDisplay = deviceSigningDisplay(adapter.vendor, {
		message: deviceMessage,
		messageHash: deviceMessageHash,
	})

	const [signerBlockedReason, setSignerBlockedReason] = useState<string | null>(null)
	const signBlockedReason =
		signerBlockedReason ?? manualSignBlockedReason(currentReview !== null, adapter.vendor, deviceDisplay.kind)

	// When importData is set (step advances to sign-collect), fetch decoded data and config.
	useEffect(() => {
		if (importData === null) return

		let cancelled = false

		// `allSigners` and `requiredSignatures` must always read the declared authority — never the
		// target of the decoded action — mirroring `useDecodedProposal`. This first read is
		// unchanged by the retarget below: same request, same timing.
		void Promise.all([decodeActionHex(importData.actionHex), getMultisigConfig(importData.authority)]).then(
			async ([actionRes, ownConfigRes]) => {
				if (cancelled) return

				const allSigners = ownConfigRes.ok ? ownConfigRes.data.signers : []
				if (ownConfigRes.ok) {
					setRequiredSignatures(ownConfigRes.data.threshold)
				}

				if (!actionRes.ok || actionRes.data.kind === 'unknown') {
					setSignError('Could not decode the imported action for review. Import the bundle again.')
					return
				}

				const action = actionRes.data
				const decoded = { ...NOTHING_DECODED, bundle: importData, allSigners }

				if (action.kind === 'safe_harbor_address_update') {
					const proposed = { address: action.address, addressHex: action.addressHex }
					const status = await getSafeHarborStatus()

					if (cancelled) return

					setReview({
						...decoded,
						safeHarborProposed: proposed,
						safeHarborChange: buildSafeHarborChange({
							installed: status.ok ? status.data : null,
							proposed,
							isEnacted: false,
						}),
					})
					return
				}

				const target = multisigUpdateTargetAuthority(action)

				if (action.kind === 'multisig_update' && target !== null) {
					// Retarget: the decoded action may modify an authority other than the one declared
					// on import — a council rotation. The table renders against the *target's* config, read
					// here, conditionally, only when it differs.
					const targetConfig = target === importData.authority ? ownConfigRes : await getMultisigConfig(target)

					if (cancelled) return

					setReview({ ...decoded, signerSetChange: buildManualTableOrNull(action, targetConfig) })
					return
				}

				setReview(decoded)
			},
		)

		return () => {
			cancelled = true
		}
	}, [importData])

	function handleImportChange(field: keyof ManualImportForm, value: string) {
		setImportForm((prev) => ({ ...prev, [field]: value }))
		setImportErrors((prev) => ({ ...prev, [field]: undefined }))
	}

	async function handleImportSubmit() {
		const errors: ManualImportErrors = {}
		const rawHex = normalizeHex(importForm.actionHex)

		if (!rawHex) {
			errors.actionHex = 'Action hex is required'
		} else if (!isValidHex(importForm.actionHex)) {
			errors.actionHex = 'Must be valid hex (even-length, hex chars only)'
		}

		const seqNoNum = parseSequenceNumber(importForm.seqNo)
		if (seqNoNum === null) {
			errors.seqNo = 'Must be a non-negative integer'
		}

		if (!importForm.authority || !(AUTHORITIES as readonly string[]).includes(importForm.authority)) {
			errors.authority = 'Select an authority'
		}

		if (seqNoNum === null || Object.keys(errors).some((k) => errors[k as keyof ManualImportErrors] !== undefined)) {
			setImportErrors(errors)
			return
		}

		await processBundle({ actionHex: rawHex, seqNo: seqNoNum, authority: importForm.authority, signatures: [] })
	}

	async function handleSign() {
		if (!importData || !allowsSigning(chainState) || signBlockedReason !== null || isSigning) return

		setIsSigning(true)
		setSignError(null)
		try {
			const signed = await adapter.signSighash(importData.sighashHex, {
				seqno: importData.seqNo,
				collected: {
					signerKeys: localSignatures.map((signature) => signature.signerPubkey),
					requiredSignatures: storedThreshold,
				},
				actionHex: importData.actionHex,
			})
			setLocalSignatures((prev) => {
				const exists = prev.some((s) => s.signerPubkey.toLowerCase() === signed.publicKeyHex.toLowerCase())
				if (exists) return prev
				return [...prev, { signerPubkey: signed.publicKeyHex, signatureHex: signed.signatureHex, source: 'local' }]
			})
		} catch (e) {
			setSignError(String(e))
		} finally {
			setIsSigning(false)
		}
	}

	async function processBundle(bundle: ManualBundleJson) {
		const rawHex = normalizeHex(bundle.actionHex)

		const errors: ManualImportErrors = {}
		if (!rawHex || !isValidHex(rawHex)) errors.actionHex = 'Bundle: missing or invalid actionHex'
		if (parseSequenceNumber(bundle.seqNo) === null) errors.seqNo = 'Bundle: invalid seqNo'
		if (!bundle.authority || !(AUTHORITIES as readonly string[]).includes(bundle.authority))
			errors.authority = 'Bundle: missing or unknown authority'

		if (Object.values(errors).some(Boolean)) {
			setImportErrors(errors)
			return
		}

		setImportForm({ actionHex: rawHex, seqNo: String(bundle.seqNo), authority: bundle.authority })
		setImportErrors({})
		setIsValidating(true)

		try {
			const [decodeRes, sighashRes, configRes] = await Promise.all([
				decodeActionHex(rawHex),
				computeSighash(bundle.seqNo, rawHex),
				getMultisigConfig(bundle.authority),
			])

			if (!decodeRes.ok) {
				setImportErrors({ actionHex: `Decode failed: ${decodeRes.error}` })
				return
			}
			if (decodeRes.data.kind === 'unknown') {
				setImportErrors({ actionHex: 'Unknown action kind — cannot decode this hex' })
				return
			}
			const target =
				decodeRes.data.kind === 'cancel' ? await decodeActionHex(decodeRes.data.targetActionHex) : decodeRes
			if (!target.ok || target.data.kind === 'unknown') {
				setImportErrors({ actionHex: 'Could not decode the action that this cancel targets.' })
				return
			}

			const authorizingAuthority = decodedActionAuthorizingAuthority(target.data)
			if (authorizingAuthority !== null && authorizingAuthority !== bundle.authority) {
				setImportErrors({
					authority: `This action must be authorized by ${authorizingAuthority}, not ${bundle.authority}`,
				})
				return
			}
			if (!sighashRes.ok) {
				setImportErrors({ actionHex: `Sighash failed: ${sighashRes.error}` })
				return
			}

			setSignerBlockedReason(
				configRes.ok && (await walletIsNotSigner(wallet?.publicKeyHex, configRes.data.signers))
					? `Your key is not a signer for ${bundle.authority}`
					: null,
			)

			const bundleSigs = bundle.signatures
				.filter(
					(s): s is { signerPubkey: string; signatureHex: string } =>
						typeof s === 'object' &&
						s !== null &&
						typeof (s as Record<string, unknown>).signerPubkey === 'string' &&
						typeof (s as Record<string, unknown>).signatureHex === 'string',
				)
				.map((s): ManualSignature => ({ signerPubkey: s.signerPubkey, signatureHex: s.signatureHex, source: 'pasted' }))

			const imported: ManualImportData = {
				actionHex: rawHex,
				seqNo: bundle.seqNo,
				requiredSignatures: bundle.requiredSignatures ?? (configRes.ok ? configRes.data.threshold : undefined),
				hasCancel: bundle.hasCancel,
				status: bundle.status,
				broadcastStatus: bundle.broadcastStatus,
				authority: bundle.authority,
				sighashHex: sighashRes.data.sighashHex,
				actionType: actionTypeFromDecoded(decodeRes.data),
			}
			const state = await getProposalState(rawHex, bundle.seqNo, {
				signerKeys: bundleSigs.map((signature) => signature.signerPubkey),
				requiredSignatures: imported.requiredSignatures,
			})
			setObservation({ bundle: imported, signatures: bundleSigs, state })
			setImportData(imported)
			setLocalSignatures(bundleSigs)
			setRequiredSignatures(configRes.ok ? configRes.data.threshold : null)
			setStep('sign-collect')
		} finally {
			setIsValidating(false)
		}
	}

	async function handleLoadFromJson(file: File) {
		let parsed: unknown
		try {
			parsed = JSON.parse(await file.text())
		} catch {
			setImportErrors({ actionHex: 'Invalid JSON file' })
			return
		}

		if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
			setImportErrors({ actionHex: 'Invalid bundle format' })
			return
		}

		const obj = parsed as Record<string, unknown>
		const rawHex = typeof obj.actionHex === 'string' ? normalizeHex(obj.actionHex) : ''
		const seqNoRaw = parseSequenceNumber(obj.seqNo) ?? -1
		const authority = typeof obj.authority === 'string' ? obj.authority : ''
		const signatures = Array.isArray(obj.signatures) ? (obj.signatures as ManualBundleJson['signatures']) : []

		const threshold = obj.requiredSignatures
		if (threshold != null && (typeof threshold !== 'number' || !Number.isSafeInteger(threshold) || threshold < 1)) {
			setImportErrors({ actionHex: 'Bundle: invalid required signature count' })
			return
		}
		await processBundle({
			actionHex: rawHex,
			seqNo: seqNoRaw,
			authority,
			signatures,
			requiredSignatures: threshold ?? undefined,
			status: proposalStatusSchema.safeParse(obj.status).data,
			broadcastStatus: broadcastStatusSchema.safeParse(obj.broadcastStatus).data,
			hasCancel: obj.cancelProposal != null || obj.hasCancel === true,
		})
	}

	const initialBundleRef = useRef(initialBundle)
	useEffect(() => {
		if (initialBundleRef.current) void processBundle(initialBundleRef.current)
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []) // runs once on mount — initialBundleRef is stable

	function handlePasteSignatures(sigs: PastedSignature[], _broadcastState?: unknown) {
		setLocalSignatures((prev) => {
			const existingKeys = new Set(prev.map((s) => s.signerPubkey.toLowerCase()))
			const newSigs = sigs
				.filter((s) => !existingKeys.has(s.signerPubkey.toLowerCase()))
				.map((s): ManualSignature => ({ ...s, source: 'pasted' }))
			return [...prev, ...newSigs]
		})
	}

	async function handleAdvanceToBroadcast() {
		if (chainState !== 'open' || !hasQuorum || !importData || feeRateSatPerKvb === null) return
		setBroadcastPhase('preparing')
		setBroadcastError(null)
		setStep('broadcast')

		const prepInput: BroadcastManualInput = {
			actionHex: importData.actionHex,
			seqNo: importData.seqNo,
			authority: importData.authority,
			signatures: localSignatures.map(({ signerPubkey, signatureHex }) => ({ signerPubkey, signatureHex })),
			feeRateSatPerKvb,
			requiredSignatures: storedThreshold,
		}

		const res = await prepareBroadcastManual(prepInput)
		if (res.ok) {
			setBroadcastBundle(res.data)
			setBroadcastPhase('confirming')
		} else {
			setBroadcastError(res.error)
			setBroadcastPhase('error')
		}
	}

	async function handleConfirmBroadcast() {
		if (!importData || feeRateSatPerKvb === null) return
		setBroadcastPhase('broadcasting')
		setBroadcastError(null)

		const input: BroadcastManualInput = {
			actionHex: importData.actionHex,
			seqNo: importData.seqNo,
			authority: importData.authority,
			signatures: localSignatures.map(({ signerPubkey, signatureHex }) => ({ signerPubkey, signatureHex })),
			feeRateSatPerKvb,
			requiredSignatures: storedThreshold,
		}

		const res = await broadcastManualProposal(input)
		if (res.ok) {
			setCommitTxid(res.data.commitTxid ?? null)
			setRevealTxid(res.data.revealTxid ?? null)
			setBroadcastPhase('done')
		} else {
			setBroadcastError(res.error)
			setBroadcastPhase('error')
		}
	}

	function handleBackToSignCollect() {
		setStep('sign-collect')
		setBroadcastPhase('idle')
		setBroadcastError(null)
		setBroadcastBundle(null)
	}

	async function handleCreateCancel() {
		if (!importData || chainState !== 'queued' || importData.hasCancel) return
		const result = await buildCancelActionHex(importData.actionHex, importData.seqNo)

		if (!result.ok) {
			setSignError(result.error)
			return
		}

		setSignError(null)
		await processBundle({
			actionHex: result.data.actionHex,
			seqNo: result.data.seqNo,
			authority: importData.authority,
			signatures: [],
		})
	}

	function handleReset() {
		setStep('import')
		setImportForm({ actionHex: '', seqNo: '', authority: '' })
		setImportErrors({})
		setIsValidating(false)
		setImportData(null)
		setReview(null)
		setLocalSignatures([])
		setRequiredSignatures(null)
		setIsSigning(false)
		setSignError(null)
		setBroadcastPhase('idle')
		setBroadcastBundle(null)
		setBroadcastError(null)
		setCommitTxid(null)
		setRevealTxid(null)
	}

	return {
		step,
		// step 1
		importForm,
		importErrors,
		isValidating,
		handleImportChange,
		handleImportSubmit,
		handleLoadFromJson,
		// step 2
		importData,
		chainState,
		handleCreateCancel,
		decodedData,
		deviceDisplay,
		signBlockedReason,
		localSignatures,
		requiredSignatures,
		hasQuorum,
		isSigning,
		signError,
		handleSign,
		handlePasteSignatures,
		handleAdvanceToBroadcast,
		// step 3
		broadcastPhase,
		broadcastBundle,
		broadcastErrorDetail,
		commitTxid,
		revealTxid,
		handleConfirmBroadcast,
		handleBackToSignCollect,
		handleReset,
	}
}

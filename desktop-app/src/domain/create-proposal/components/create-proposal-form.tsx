import type { SequenceNumber } from '@/lib/sequence-number'
import { NavigationGuardModal } from '@/components/navigation-guard-modal'
import { useNavigationGuard } from '@/hooks/use-navigation-guard'
import { zodResolver } from '@hookform/resolvers/zod'
import type { CurrentVk } from '@/api/asm-state'
import type { Proposal } from '@/api/proposals'
import type { WalletVendor } from '@/wallet/types'
import type { MultisigTargetAuthority } from '@/api/action-builder'
import { authorityDisplayName } from '@/lib/authority-label'
import { defconLevelOf } from '@/lib/defcon-copy'
import { deviceCopy } from '@/lib/device-copy'
import { deviceSigningDisplay, signingMessageSection } from '@/lib/device-signing-display'
import { useDeviceSigningMessage } from '@/hooks/use-device-signing-message'
import { EyeGrayIcon, PencilWhiteIcon } from '@/assets/icons'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { FormProvider, useForm, useWatch } from 'react-hook-form'
import {
	isSessionExpiredReauthError,
	SESSION_EXPIRED_REAUTH_MESSAGE,
} from '@/domain/create-proposal/hooks/use-create-proposal'
import { useMultisigConfig } from '../hooks/use-multisig-config'
import { useSafeHarbor } from '@/hooks/use-safe-harbor-status'
import { isSignerUpdateActionType } from '../model/action-type-predicates'
import { getActionTypeOptions, getDefaultActionType } from '../model/action-type-config'
import type { ProposalPreview } from '../model/create-proposal.types'
import { buildCreateProposalFormSchema, type CreateProposalFormValues } from '../model/create-proposal.schema'
import { multisigTargetAuthority } from '../model/multisig-target'
import { fieldErrorClass, numberInputClass, textInputClass } from '../model/create-proposal-form-styles'
import { ActionTypeCard, LabelWithTooltip } from './create-proposal-form-primitives'
import { CreateProposalPreview } from './create-proposal-preview'
import { DefconFormFields } from './defcon-form-fields'
import { OperatorSetUpdateFormFields } from './operator-set-update-form-fields'
import { SequencerKeyUpdateFormFields } from './sequencer-key-update-form-fields'
import { SafeHarborAddressFormFields } from './safe-harbor-address-form-fields'
import { SignerUpdateFormFields } from './signer-update-form-fields'
import { VkUpdateFormFields } from './vk-update-form-fields'

type Props = {
	authorityLabel: string
	authority: MultisigTargetAuthority
	/** Signer connected in this session — drives the device-specific signing copy. */
	walletVendor: WalletVendor
	nextSeqNo: SequenceNumber | null
	isLoadingSeqNo: boolean
	currentVk: CurrentVk | null
	isLoadingCurrentVk: boolean
	currentOperators: string[]
	isLoadingOperators: boolean
	isSubmitting: boolean
	error: string | null
	/** Clears the error above, called whenever a field changes — see the effect that uses it. */
	onClearError: () => void
	createdProposal: Proposal | null
	onCancel: () => void
	onPreviewValid: (data: CreateProposalFormValues) => Promise<ProposalPreview | null>
	onSubmitValid: (data: CreateProposalFormValues) => Promise<void>
	onReauthenticate: () => Promise<void>
}

const defaultFormValues: CreateProposalFormValues = {
	actionType: 'signer_update',
	seqNo: '',
	title: '',
	keysToAdd: [{ value: '' }],
	keysToRemove: [{ value: '' }],
	threshold: '2',
	vkTypeId: 'always_accept',
	newVkHex: '',
	operatorsToAdd: [{ value: '' }],
	operatorIndicesToRemove: [{ value: '' }],
	newSequencerKeyHex: '',
	newSafeHarborAddress: '',
	defconConfirm: '',
	defconMessage: '',
}

export function CreateProposalForm({
	authorityLabel,
	authority,
	walletVendor,
	nextSeqNo,
	isLoadingSeqNo,
	currentVk,
	isLoadingCurrentVk,
	currentOperators,
	isLoadingOperators,
	isSubmitting,
	error,
	onClearError,
	createdProposal,
	onCancel,
	onPreviewValid,
	onSubmitValid,
	onReauthenticate,
}: Props) {
	const [isPreviewMode, setIsPreviewMode] = useState(false)
	const [preview, setPreview] = useState<ProposalPreview | null>(null)
	const [frozenAtPreview, setFrozenAtPreview] = useState<CreateProposalFormValues | null>(null)
	const [showReauthModal, setShowReauthModal] = useState(false)
	const [reauthError, setReauthError] = useState<string | null>(null)
	const [isReauthenticating, setIsReauthenticating] = useState(false)
	const [pendingAction, setPendingAction] = useState<'preview' | 'submit' | null>(null)

	const actionTypeOptions = useMemo(() => getActionTypeOptions(authority), [authority])

	// react-hook-form needs a `resolver` at the `useForm()` call below, but the *correct* one
	// depends on `actionType` — a value only available from `useWatch(form.control)`, which needs
	// `form` to already exist. State bridges the one-render gap: `useForm()` reads whatever
	// resolver the *previous* render committed, and the layout effect after `useWatch` (below)
	// commits this render's fresh one before the browser paints the loaded config. A passive effect
	// would expose one frame where the buttons could use a resolver for the previous target.
	const [resolver, setResolver] = useState(() =>
		zodResolver(
			buildCreateProposalFormSchema({
				currentMultisigSigners: null,
				currentMultisigThreshold: null,
				authority,
				currentSafeHarborAddress: null,
			}),
		),
	)

	const form = useForm<CreateProposalFormValues, unknown, CreateProposalFormValues>({
		resolver,
		defaultValues: { ...defaultFormValues, actionType: getDefaultActionType(authority) },
		mode: 'all',
		reValidateMode: 'onChange',
	})

	const { handleSubmit, reset, formState, getValues, control, trigger } = form

	const watchedValues = useWatch({ control })

	// The error under the buttons is a verdict on the values a rejected preview or submit was
	// given, and it used to survive until the next one — so it stayed on screen under a field the
	// signer had already corrected, contradicting the resolved signing message two fields above.
	// Keyed on the values themselves, serialized: setting the error re-renders the form without
	// changing them, and that must not clear the error it just set.
	const watchedValuesKey = JSON.stringify(watchedValues)
	useEffect(() => {
		onClearError()
	}, [watchedValuesKey, onClearError])
	const actionType = watchedValues?.actionType ?? getDefaultActionType(authority)
	const keysToAddWatched = watchedValues?.keysToAdd
	const keysToRemoveWatched = watchedValues?.keysToRemove
	const isSignerUpdate = isSignerUpdateActionType(actionType)

	// Constraint 2: the target is decided by the action, never the session. `authority` here is
	// the session the screen already resolved, not a fresh `useSession()` call.
	const targetAuthority = multisigTargetAuthority(actionType, authority)
	const { multisigConfig, multisigConfigVersion, isLoadingConfig } = useMultisigConfig(targetAuthority)

	// §4.8: if the read failed, `isLoadingConfig` goes false and `multisigConfig` stays null — the
	// schema would then validate against nothing, which the contract forbids. Both buttons must
	// stay disabled until the read either succeeds or the signer switches to a different target.
	const isConfigUnavailable = isSignerUpdate && !isLoadingConfig && multisigConfig === null

	// Same shape, same reason, for the destination this action replaces: without it the form can
	// neither show what is being replaced nor refuse a rotation to the address already installed,
	// and that second rule is what keeps a no-op from reporting as Enacted.
	const isSafeHarborAction = actionType === 'safe_harbor_address_update'
	const { safeHarbor, isLoading: isLoadingSafeHarbor } = useSafeHarbor(isSafeHarborAction)
	const isSafeHarborUnavailable = isSafeHarborAction && !isLoadingSafeHarbor && safeHarbor === null

	const createProposalSchema = useMemo(
		() =>
			buildCreateProposalFormSchema({
				currentMultisigSigners: multisigConfig?.signers ?? null,
				currentMultisigThreshold: multisigConfig?.threshold ?? null,
				authority,
				currentSafeHarborAddress: safeHarbor?.address ?? null,
			}),
		[multisigConfig, authority, safeHarbor],
	)

	useLayoutEffect(() => {
		setResolver(() => zodResolver(createProposalSchema))
	}, [createProposalSchema])

	const signerKeysDigest = isSignerUpdate
		? [
				multisigConfigVersion,
				JSON.stringify((keysToAddWatched ?? []).map((r) => r.value)),
				JSON.stringify((keysToRemoveWatched ?? []).map((r) => r.value)),
			].join('|')
		: ''

	useEffect(() => {
		if (!isSignerUpdate || signerKeysDigest === '') return
		void trigger('threshold')
	}, [isSignerUpdate, signerKeysDigest, trigger])

	// Separates a target switch from a same-target refetch: `keysToRemove` and `threshold`
	// already mirror the target's config on every version bump, but `keysToAdd` must only be
	// cleared when the target actually changed — otherwise keys a signer chose against the
	// previous target would silently be reinterpreted as adds against the new one.
	const lastAppliedTargetRef = useRef<MultisigTargetAuthority | null>(null)

	useEffect(() => {
		if (multisigConfigVersion === 0 || multisigConfig === null) return
		const targetChanged = lastAppliedTargetRef.current !== targetAuthority
		lastAppliedTargetRef.current = targetAuthority
		const current = getValues()
		reset({
			...current,
			keysToAdd: targetChanged ? [{ value: '' }] : current.keysToAdd,
			keysToRemove: [{ value: '' }],
			threshold: String(multisigConfig.threshold),
		})
	}, [multisigConfigVersion, multisigConfig, targetAuthority, reset, getValues])

	useEffect(() => {
		if (nextSeqNo === null) return
		const current = getValues('seqNo')
		if (current.trim() === '') {
			form.setValue('seqNo', String(nextSeqNo), { shouldValidate: false })
		}
	}, [nextSeqNo, form, getValues])

	useEffect(() => {
		if (!isPreviewMode || frozenAtPreview === null || watchedValues === undefined) {
			return
		}
		if (JSON.stringify(watchedValues) !== JSON.stringify(frozenAtPreview)) {
			exitPreview()
		}
	}, [watchedValues, isPreviewMode, frozenAtPreview])

	// The device never renders the SPS-65 sighash, so the review step also resolves what it does
	// render (canonical message / its SHA-256) for the exact action being signed (#402).
	const { message: deviceMessage, messageHash: deviceMessageHash } = useDeviceSigningMessage(
		preview?.seqNo ?? null,
		preview?.actionHex ?? null,
	)
	const deviceDisplay = deviceSigningDisplay(walletVendor, {
		message: deviceMessage,
		messageHash: deviceMessageHash,
	})

	const previewData = frozenAtPreview ?? getValues()
	const previewAddingKeys = previewData.keysToAdd.map((row) => row.value.trim()).filter((value) => value.length > 0)
	const previewRemovingKeys = previewData.keysToRemove
		.map((row) => row.value.trim())
		.filter((value) => value.length > 0)
	function exitPreview() {
		setIsPreviewMode(false)
		setPreview(null)
		setFrozenAtPreview(null)
	}

	function askToReauthenticate(action: 'preview' | 'submit') {
		setPendingAction(action)
		setReauthError(null)
		setShowReauthModal(true)
	}

	async function handlePreviewClick() {
		const isValid = await trigger(undefined, { shouldFocus: true })
		if (!isValid) return
		try {
			const snapshot = getValues()
			const nextPreview = await onPreviewValid(snapshot)
			if (nextPreview === null) return
			setFrozenAtPreview(snapshot)
			setPreview(nextPreview)
			setIsPreviewMode(true)
		} catch (error) {
			if (isSessionExpiredReauthError(error)) askToReauthenticate('preview')
		}
	}

	async function handleSubmitAttempt(data: CreateProposalFormValues) {
		if (frozenAtPreview === null || JSON.stringify(data) !== JSON.stringify(frozenAtPreview)) {
			exitPreview()
			return
		}
		try {
			await onSubmitValid(frozenAtPreview)
		} catch (error) {
			if (isSessionExpiredReauthError(error)) askToReauthenticate('submit')
		}
	}

	async function handleReauthenticateAndRetry() {
		setReauthError(null)
		setIsReauthenticating(true)
		try {
			await onReauthenticate()
			setShowReauthModal(false)
			const actionToRetry = pendingAction
			setPendingAction(null)
			if (actionToRetry === 'preview') {
				await handlePreviewClick()
			} else if (actionToRetry === 'submit') {
				await handleSubmitAttempt(getValues())
			}
		} catch (error) {
			setReauthError(String(error))
		} finally {
			setIsReauthenticating(false)
		}
	}

	// Both Defcon levers sweep the same funds, so both carry the danger palette all the way through
	// the review step — the last control the signer touches must not look like every other one.
	// Only the copy inside distinguishes them: one is irreversible, the other cancelable until it
	// activates.
	const defconLevel = defconLevelOf(actionType)
	const isDestructive = defconLevel !== null
	const blocker = useNavigationGuard(formState.isDirty && createdProposal === null)
	const isActionBlocked =
		isSubmitting ||
		isLoadingConfig ||
		isConfigUnavailable ||
		isLoadingSafeHarbor ||
		isSafeHarborUnavailable ||
		!formState.isValid

	return (
		<FormProvider {...form}>
			<NavigationGuardModal blocker={blocker} />
			<div className="w-full max-w-[760px]">
				<div className="mb-6">
					{isPreviewMode ? (
						<>
							<button
								type="button"
								className="mb-4 flex items-center gap-1.5 text-body text-[#6b7280] hover:text-[#111827]"
								onClick={exitPreview}
							>
								<span>←</span> Back to new proposal
							</button>
							<h1 className="m-0 font-display text-[2rem] font-normal leading-[1.15] text-[#0a0a0a]">
								Review &amp; Sign
							</h1>
							{/* Once the signature is in, the preview below owns the "submitted" message —
							    keeping the pre-signature prompt here would contradict it (#422). */}
							{createdProposal === null && (
								<p className="m-0 mt-2 text-body text-[#6b7280]">
									You are signing the proposal you just drafted. {deviceCopy(walletVendor).reviewPrompt}
								</p>
							)}
						</>
					) : (
						<>
							<button
								type="button"
								className="mb-4 flex items-center gap-1.5 text-body text-[#6b7280] hover:text-[#111827]"
								onClick={onCancel}
							>
								← Back to proposals
							</button>
							<h1 className="m-0 font-display text-[2rem] font-normal leading-[1.15] text-[#0a0a0a]">
								Create {authorityLabel} proposal
							</h1>
							<p className="m-0 mt-2 text-body text-[#6b7280]">
								Authority: <span className="font-semibold text-[#111827]">{authorityLabel}</span> · You will sign this
								proposal immediately after creation.
							</p>
						</>
					)}
				</div>

				<form
					className="rounded-2xl border border-[#e5e7eb] bg-white p-8"
					onSubmit={handleSubmit((data) => void handleSubmitAttempt(data))}
					noValidate
				>
					{isPreviewMode ? (
						<CreateProposalPreview
							title={previewData.title}
							actionType={previewData.actionType}
							seqNo={previewData.seqNo}
							keysToAdd={previewAddingKeys}
							keysToRemove={previewRemovingKeys}
							threshold={previewData.threshold}
							vkTypeId={previewData.vkTypeId}
							newVkHex={previewData.newVkHex}
							newSafeHarborAddress={previewData.newSafeHarborAddress}
							currentSafeHarbor={safeHarbor}
							operatorsToAdd={previewData.operatorsToAdd.map((r) => r.value.trim()).filter((v) => v.length > 0)}
							operatorIndicesToRemove={previewData.operatorIndicesToRemove
								.map((r) => r.value.trim())
								.filter((v) => v.length > 0)}
							newSequencerKeyHex={previewData.newSequencerKeyHex}
							deviceDisplay={deviceDisplay}
							signingMessage={signingMessageSection(deviceDisplay, deviceMessage)}
							authorityLabel={authorityLabel}
							walletVendor={walletVendor}
							currentSigners={multisigConfig?.signers ?? []}
							currentThreshold={multisigConfig?.threshold ?? 0}
							createdProposal={createdProposal}
						/>
					) : (
						<div className="flex flex-col gap-6">
							<div>
								<p className="mb-3 text-body font-medium text-[#111827]">Action type</p>
								<div className={`grid gap-3 ${actionTypeOptions.length > 1 ? 'grid-cols-2' : 'grid-cols-1'}`}>
									{actionTypeOptions.map((option) => (
										<ActionTypeCard
											key={option.actionType}
											title={option.title}
											description={option.description}
											selected={actionType === option.actionType}
											onClick={() => {
												if (option.actionType === actionType) return
												form.setValue('actionType', option.actionType, { shouldValidate: true, shouldDirty: true })
												// The typed confirmation is evidence that the signer read *this* form. Carrying
												// it across a switch would hand the next action a gate somebody else passed.
												// Not validated: an untouched field must not open with an error on it.
												form.setValue('defconConfirm', '')
											}}
										/>
									))}
								</div>
							</div>

							<div className="max-w-[180px]">
								<LabelWithTooltip
									label="Sequence number"
									tooltip="The monotonically increasing sequence number for this proposal. Must match the expected next value on-chain."
								/>
								<div className="relative">
									<input
										type="number"
										min={0}
										className={numberInputClass}
										{...form.register('seqNo')}
										placeholder={isLoadingSeqNo ? 'Loading…' : '0'}
										disabled={isLoadingSeqNo}
									/>
									{isLoadingSeqNo && (
										<span className="absolute right-8 top-1/2 -translate-y-1/2 text-label text-[#6b7280]">...</span>
									)}
								</div>
								{!isLoadingSeqNo && nextSeqNo !== null && !formState.dirtyFields.seqNo && (
									<p className="mt-1 text-label text-[#6b7280]">Auto-detected from chain</p>
								)}
								{formState.errors.seqNo?.message && <p className={fieldErrorClass}>{formState.errors.seqNo.message}</p>}
							</div>

							<div>
								<label className="text-body font-medium text-[#111827]">Title</label>
								<input
									type="text"
									className={textInputClass}
									{...form.register('title')}
									data-testid="e2e-create-proposal-title"
									placeholder="e.g. Rotate verification key (Q2 2026)"
								/>
								{formState.errors.title?.message && <p className={fieldErrorClass}>{formState.errors.title.message}</p>}
							</div>

							{defconLevel !== null ? (
								// Keyed by level: switching between the two remounts rather than carrying one
								// lever's resolved action hex, and its signing message, into the other's form.
								<DefconFormFields key={defconLevel} level={defconLevel} />
							) : isSignerUpdateActionType(actionType) ? (
								<SignerUpdateFormFields
									isLoadingConfig={isLoadingConfig}
									currentSigners={multisigConfig?.signers ?? []}
									currentThreshold={multisigConfig?.threshold ?? 0}
								/>
							) : actionType === 'operator_set_update' ? (
								<OperatorSetUpdateFormFields
									isLoadingConfig={isLoadingConfig}
									currentOperators={currentOperators}
									isLoadingOperators={isLoadingOperators}
								/>
							) : actionType === 'sequencer_key_update' ? (
								<SequencerKeyUpdateFormFields />
							) : isSafeHarborAction ? (
								<SafeHarborAddressFormFields safeHarbor={safeHarbor} isLoadingSafeHarbor={isLoadingSafeHarbor} />
							) : (
								<VkUpdateFormFields currentVk={currentVk} isLoadingCurrentVk={isLoadingCurrentVk} />
							)}

							{isConfigUnavailable && (
								<div className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3 text-body text-danger-deep">
									Could not load the signer set for {authorityDisplayName(targetAuthority)}. Try again before
									continuing.
								</div>
							)}

							{isSafeHarborUnavailable && (
								<div className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3 text-body text-danger-deep">
									Could not load the current safe harbor destination. Try again before continuing — without it this form
									cannot tell a real change from one that would do nothing.
								</div>
							)}
						</div>
					)}

					{error && !isPreviewMode && (
						<div className="mt-6 rounded-xl border border-danger-border bg-danger-surface px-4 py-3 text-body text-danger-deep">
							{error}
						</div>
					)}

					<div className="mt-8 border-t border-[#e5e7eb] pt-5">
						<div className="flex items-center justify-end gap-3">
							{isPreviewMode ? (
								createdProposal ? (
									<button
										type="button"
										className="flex items-center gap-2 rounded-lg bg-[#0a0a0a] px-6 py-2.5 text-body font-medium text-white hover:bg-[#1a1a1a]"
										onClick={onCancel}
									>
										Continue →
									</button>
								) : (
									<>
										{error && <p className="mr-auto text-body text-danger-strong">{error}</p>}
										<button
											type="submit"
											data-testid="e2e-create-proposal-sign-submit"
											className={`flex items-center gap-2 rounded-lg px-5 py-2.5 text-body font-medium text-white disabled:cursor-not-allowed disabled:bg-[#9ca3af] ${
												isDestructive ? 'bg-danger hover:bg-danger-strong' : 'bg-[#0a0a0a] hover:bg-[#1a1a1a]'
											}`}
											disabled={isActionBlocked}
										>
											<PencilWhiteIcon width={14} height={14} className="block shrink-0" />
											{isSubmitting ? 'Signing...' : 'Sign and Create Proposal'}
										</button>
									</>
								)
							) : (
								<>
									<button
										type="button"
										className="rounded-full border border-[#0a0a0a] bg-white px-6 py-2.5 text-body font-medium text-[#0a0a0a] hover:bg-bg-base"
										onClick={onCancel}
										disabled={isSubmitting}
									>
										Cancel
									</button>
									<button
										type="button"
										data-testid="e2e-create-proposal-preview"
										className={`flex items-center gap-2 rounded-lg border bg-white px-5 py-2.5 text-body font-medium disabled:cursor-not-allowed disabled:opacity-50 ${
											isDestructive
												? 'border-danger text-danger-deep hover:bg-danger-surface'
												: 'border-[#0a0a0a] text-[#111827] hover:bg-bg-base'
										}`}
										disabled={isActionBlocked}
										onClick={() => void handlePreviewClick()}
									>
										<EyeGrayIcon width={15} height={15} className="block shrink-0" />
										Preview and Create
									</button>
								</>
							)}
						</div>
					</div>
				</form>
			</div>
			{showReauthModal && (
				<div className="fixed inset-0 z-50 flex items-center justify-center bg-[#111827]/40 p-4">
					<div className="w-full max-w-md rounded-2xl border border-[#e5e7eb] bg-white p-6 shadow-xl">
						<p className="m-0 text-heading font-semibold text-[#111827]">Session expired</p>
						<p className="m-0 mt-2 text-body text-[#6b7280]">{SESSION_EXPIRED_REAUTH_MESSAGE}</p>
						{reauthError && <p className="m-0 mt-3 text-body text-danger-strong">{reauthError}</p>}
						<div className="mt-6 flex items-center justify-end gap-3">
							<button
								type="button"
								className="rounded-full border border-[#0a0a0a] bg-white px-5 py-2 text-body font-medium text-[#0a0a0a] hover:bg-bg-base disabled:opacity-50"
								onClick={() => {
									setPendingAction(null)
									setShowReauthModal(false)
								}}
								disabled={isReauthenticating}
							>
								Cancel
							</button>
							<button
								type="button"
								className="rounded-lg bg-[#0a0a0a] px-5 py-2 text-body font-medium text-white hover:bg-[#1a1a1a] disabled:bg-[#9ca3af]"
								onClick={() => void handleReauthenticateAndRetry()}
								disabled={isReauthenticating}
							>
								{isReauthenticating ? 'Re-authenticating...' : 'Re-authenticate'}
							</button>
						</div>
					</div>
				</div>
			)}
		</FormProvider>
	)
}

/** Tauri contract for the four ASM admin roles. See docs/specs/asm-admin-local-database.md. */
export type AsmAuthority = 'strata_admin' | 'sequencer_manager' | 'alpen_admin' | 'security_council'

export type AsmStatus =
	'pending' | 'approved' | 'awaiting_enactment' | 'expired' | 'enacted' | 'canceled' | 'superseded' | 'outcome_unknown'

export type AsmActionType =
	| 'multisig_update'
	| 'council_signer_update'
	| 'vk_update'
	| 'operator_set_update'
	| 'sequencer_key_update'
	| 'safe_harbor_address_update'
	| 'defcon_1'
	| 'defcon_3'
	| 'cancel'

/** Decimal u64 in IPC. Leave the JSON bundle text intact when importing and exporting. */
export type AsmSequenceNumber = string

export type AsmTxids = {
	commitTxid: string
	revealTxid: string
}

export type AsmDelivery =
	| { status: 'mined'; height: number }
	| { status: 'mempool' | 'missing' }
	| { status: 'unknown' | 'refused'; reason: string }

export type AsmOwnSend = AsmTxids & {
	childTxid: string | null
	commit: AsmDelivery
	reveal: AsmDelivery
	child: AsmDelivery
	packageRefused: boolean
	checkedAtUnixSeconds: number
	canRaise: boolean
	saveBundle: boolean
	failure?: AsmBroadcastFailure
}

export type AsmRaisePreview = {
	bundleId: string
	revealTxid: string
	previousChildTxid: string | null
	feeRateSatPerKvb: number
	previousFeeSats: number
	minimumFeeSats: number
	childFeeSats: number
	childVbytes: number
	inputCount: number
	addsCoins: boolean
	outputSats: number
	commitMined: boolean
}

export type AsmBundle = {
	bundleId: string
	authority: AsmAuthority
	seqNo: AsmSequenceNumber
	actionHex: string
	actionType: AsmActionType
	title: string
	status: AsmStatus
	signedBy: string[]
	threshold: number
	createdAtUnixSeconds: number
	expiresAtUnixSeconds: number
	/** Retain both queue values after the observed update leaves the queue. */
	activationHeight: number | null
	updateIdInQueue: number | null
	/** Can start a new cancel now. */
	isCancelable: boolean
	/** Rust selects the matching cancel to display, including after activation. */
	cancelBundleId: string | null
	/** Only a cancel has a target. It can arrive without the original bundle. */
	target: { updateId: number; actionHex: string; queued: boolean } | null
	canSend: boolean
	sendUnavailable?: string
	ownSends: AsmOwnSend[]
}

export type AsmLeftOut = {
	bundleId: string
	signerPubkey: string
	reason: string
}

export type AsmRefusal = {
	direction: 'download' | 'upload'
	bundleId: string | null
	reason: string
}

export type AsmSyncError = {
	code: 'signed_out' | 'failed'
	message: string
}

export type CancelTarget = { updateId: number; actionHex: string }

export type UnknownUpdate = CancelTarget & {
	title: string
	actionType: Exclude<AsmActionType, 'cancel'>
	details?: string
	activationHeight: number
	cancelBundleId: string | null
	isCancelable: boolean
}

export type AsmOverview = {
	unknownUpdates: UnknownUpdate[]
	asmHeight: number
	/** Admin IDs in ASM order. signedBy contains compressed public keys. */
	signers: string[]
	bundles: AsmBundle[]
}

export type AsmSync = {
	syncError: AsmSyncError | null
	refused: AsmRefusal[]
}

export type AsmSendPreview = {
	bundleId: string
	feeRateSatPerKvb: number
	commitAddress: string
	commitAmountSats: number
	commitVbytes: number
	commitFeeSats: number
	revealVbytes: number
	revealFeeSats: number
	childVbytes: number
	childFeeSats: number
	totalFeeSats: number
}

export type AsmBroadcastFailure = {
	code: 'broadcast_failed'
	message: string
	commitTxHex: string
	revealTxHex: string
	childTxHex: string
}

type Scope = { authority: AsmAuthority }
type SelectedBundle = Scope & { bundleId: string }
/** Use the connected wallet's key online and offline. */
type Signature = { signerPubkey: string; signatureHex: string }
type SignedAction = Scope & Signature & { seqNo: AsmSequenceNumber; actionHex: string }

/** Raw invoke arguments and resolved values. Broadcast outcomes are returned per transaction. */
type Command<Input, Output> = { input: Input; output: Output; error: string }

export type AsmAdminCommands = {
	asm_admin_overview: Command<Scope, AsmOverview>
	asm_admin_sync: Command<Scope & { baseUrl: string }, AsmSync>
	asm_admin_next_seq_no: Command<Scope, AsmSequenceNumber>
	asm_admin_create: Command<SignedAction, string>
	asm_admin_sign: Command<SelectedBundle & Signature, string>
	asm_admin_import_bundle: Command<Scope & { text: string }, { bundleId: string; leftOut: AsmLeftOut[] }>
	asm_admin_export_bundle: Command<SelectedBundle, string>
	/** Prepare and create by queue ID and action. View, sign and send by the cancel's own ID. */
	asm_admin_prepare_cancel: Command<Scope & { target: CancelTarget }, { seqNo: AsmSequenceNumber; actionHex: string }>
	asm_admin_cancel: Command<SignedAction & { target: CancelTarget }, string>
	asm_admin_prepare_send: Command<SelectedBundle & { feeRateSatPerKvb: number }, AsmSendPreview>
	asm_admin_send: Command<Scope & { preview: AsmSendPreview; baseUrl: string | null }, AsmOwnSend>
	asm_admin_prepare_raise_fee: Command<
		SelectedBundle & { revealTxid: string; feeRateSatPerKvb: number },
		AsmRaisePreview
	>
	asm_admin_raise_fee: Command<Scope & { preview: AsmRaisePreview }, AsmOwnSend>
}

/** Existing signing calls with lossless sequence numbers at the IPC boundary. */
export type AsmSigningContext = { seqno: AsmSequenceNumber; actionHex: string }

export type AsmSigningCommands = {
	compute_sighash: Command<AsmSigningContext, { seqno: AsmSequenceNumber; sighashHex: string }>
	render_signing_message: Command<AsmSigningContext, string>
	hw_wallet_sign: Command<
		AsmSigningContext & { vendor: 'ledger' | 'trezor'; derivationPath: string },
		{ publicKeyHex: string; signatureHex: string }
	>
}

import { deviceCopy } from '@/lib/device-copy'
import type { WalletVendor } from '@/wallet/types'
import { broadcastFailureSchema } from '@/api/ipc-schemas'
import type { AsmBroadcastFailure } from '@/types/asm-admin'

export function broadcastFailure(raw: string): AsmBroadcastFailure | null {
	try {
		return broadcastFailureSchema.safeParse(JSON.parse(raw)).data ?? null
	} catch {
		return null
	}
}

export function satsToBtc(sats: number): string {
	return (sats / 1e8).toFixed(8)
}

export type BroadcastConfirmGateInput = {
	previewCurrent: boolean
	/** A raise can spend the existing send even if its coins are locked. */
	raising?: boolean
	isBroadcasting: boolean
	canSign: boolean
	/** Cancel flow only: `false` means the targeted action is no longer queued on the ASM. */
	targetQueued: boolean | null | undefined
	/** `null` = still loading, `undefined` = unavailable — neither can fund a commit. */
	adminWalletInfo: { balanceSats: number } | null | undefined
}

/**
 * Whether "Confirm & Send" must stay disabled.
 *
 * `adminWalletInfo == null` is loose on purpose — a wallet that is still loading and one that is
 * unavailable are equally unable to pay the commit. `targetQueued === false` is strict on purpose:
 * `null`/`undefined` mean "not applicable / not checked yet" and must not block the send.
 */
export function isBroadcastConfirmDisabled(input: BroadcastConfirmGateInput): boolean {
	return (
		!input.previewCurrent ||
		input.isBroadcasting ||
		!input.canSign ||
		input.targetQueued === false ||
		input.adminWalletInfo == null ||
		(!input.raising && input.adminWalletInfo.balanceSats === 0)
	)
}

export function fundingSignerMismatch(vendor: WalletVendor, signer: 'hardware' | 'mnemonic' | 'none') {
	return deviceCopy(vendor).isHardware && signer !== 'hardware'
}

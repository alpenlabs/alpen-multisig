import type { HwDeviceType, VerifyScriptType } from '../model/hw-device'
import { ShieldCheckMutedIcon, CheckEmeraldIcon, AlertTriangleIcon } from '@/assets/icons'
import { useVerifyOnDevice } from '../hooks/use-verify-on-device'
import { verifyOnDeviceAppearance, verifyOnDeviceClassName } from '../model/verify-on-device-appearance'
import { deviceCopy } from '@/lib/device-copy'

type VerifyOnDeviceButtonBaseProps = {
	deviceType: HwDeviceType
	/** Short label of what is being verified (e.g. 'receive address', 'Admin ID'). */
	subject: string
	/** Idle label. Defaults to the compact wording used beside a receive address. */
	label?: string
	/**
	 * `chip` is the small outlined affordance that sits next to an address. `primary`
	 * is the solid button the certificate wireframes give Step 2, where verifying on the
	 * device is half the point of the screen rather than an optional extra.
	 */
	variant?: 'chip' | 'primary'
}

type GenericAddressVerificationProps = {
	network: string
	derivationPath: string
	scriptType: Extract<VerifyScriptType, 'p2wpkh'>
	expectedAddress?: string
	receiveIndex?: never
}

type ReceiveAddressVerificationProps = {
	receiveIndex: number
	/** Defense in depth after the native session-script comparison succeeds. */
	expectedAddress: string
	network?: never
	derivationPath?: never
	scriptType?: never
}

export type VerifyOnDeviceButtonProps = VerifyOnDeviceButtonBaseProps &
	(GenericAddressVerificationProps | ReceiveAddressVerificationProps)

function isReceiveAddressVerification(
	props: VerifyOnDeviceButtonProps,
): props is VerifyOnDeviceButtonBaseProps & ReceiveAddressVerificationProps {
	return props.receiveIndex !== undefined
}

/**
 * Verify-on-device affordance (Phase 8, PRD §4.2 / §4.3.4.2): asks the connected
 * device to display the address so the signer can compare it on the device screen.
 * Surfaces verifying / confirmed / mismatch / failed states — a mismatch means the
 * device rendered a different address than the app expected, which is a security
 * alarm, not a transport error. Never renders signing material.
 */
export function VerifyOnDeviceButton(props: VerifyOnDeviceButtonProps) {
	const { deviceType, subject, expectedAddress, label = 'Verify on device', variant = 'chip' } = props
	const { state, verify } = useVerifyOnDevice({ deviceType, expectedAddress })

	function handleVerify() {
		if (isReceiveAddressVerification(props)) {
			void verify({ kind: 'admin-wallet-receive', index: props.receiveIndex })
			return
		}
		void verify({
			kind: 'address',
			derivationPath: props.derivationPath,
			network: props.network,
			scriptType: props.scriptType,
		})
	}

	// A confirmed verification ends green, like the certificate's `Signed` chip — but it stays a
	// button, because a signer may legitimately want to check again. See the model for the reasoning.
	const appearance = verifyOnDeviceAppearance(state, label, `Confirm on your ${deviceCopy(deviceType).label}…`)

	return (
		// A column, not a row: the success line used to be an inline sibling of the button, which put
		// it on the same visual line with an `mt-1.5` meant for stacking — half a line lower than the
		// pill beside it. Stacking also spares the 360px wallet panel, where this sentence wraps.
		<div className="mt-2 flex flex-col items-start gap-1.5">
			<button
				type="button"
				onClick={handleVerify}
				disabled={appearance.isBusy}
				aria-busy={appearance.isBusy}
				data-testid="e2e-wallet-verify-on-device"
				className={verifyOnDeviceClassName(state, variant)}
			>
				{appearance.icon === 'check' ? (
					<CheckEmeraldIcon width={12} height={12} />
				) : (
					<ShieldCheckMutedIcon width={12} height={12} />
				)}
				{appearance.label}
			</button>

			{state.status === 'verified' && (
				<p
					aria-live="polite"
					className="text-[11px] leading-[1.45] text-[#065f46]"
					data-testid="e2e-wallet-verify-on-device-result"
				>
					Confirmed the {subject} on your {deviceCopy(deviceType).label}.
				</p>
			)}

			{state.status === 'mismatch' && (
				<div
					aria-live="assertive"
					className="w-full rounded-lg border border-danger-border bg-danger-surface px-3 py-2"
					data-testid="e2e-wallet-verify-on-device-mismatch"
				>
					<p className="inline-flex items-start gap-1.5 text-[11px] font-medium leading-[1.45] text-danger-strong">
						<AlertTriangleIcon width={12} height={12} className="mt-px shrink-0 text-danger" />
						<span>
							Your {deviceCopy(deviceType).label} showed a different {subject}. Do not use this signer until you find
							out why.
						</span>
					</p>
					<p className="mt-1.5 break-all font-mono text-[11px] leading-[1.45] text-danger-deep">{state.address}</p>
					<p className="mt-1 text-[11px] leading-[1.45] text-[#9ca3af]">
						On a Ledger this also happens when the wrong Bitcoin app is open (mainnet vs testnet) — check that first.
					</p>
				</div>
			)}

			{state.status === 'failed' && (
				<p aria-live="polite" className="inline-flex items-start gap-1.5 text-[11px] leading-[1.45] text-danger-strong">
					<AlertTriangleIcon width={12} height={12} className="mt-px shrink-0 text-danger" />
					<span>
						Could not verify the {subject}: {state.message}
					</span>
				</p>
			)}
		</div>
	)
}

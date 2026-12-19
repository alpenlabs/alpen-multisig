import { useCallback, useState } from 'react'
import { verifyAddressOnDevice, verifyAdminWalletReceiveAddress } from '@/api/admin-wallet'
import type { HwDeviceType } from '@/api/admin-wallet'
import { matchesDeviceAddress } from '@/lib/admin-id'

export type VerifyOnDeviceState =
	| { status: 'idle' }
	| { status: 'verifying' }
	/** Device confirmed and showed exactly the address the app expected. */
	| { status: 'verified'; address: string }
	/** Device confirmed but showed a different address — a security alarm, not a transport error. */
	| { status: 'mismatch'; address: string }
	| { status: 'failed'; message: string }

type Params = {
	deviceType: HwDeviceType
	/** When set, the address the device shows is compared against this value. */
	expectedAddress?: string
}

export type VerifyOnDeviceRequest =
	| { kind: 'address'; derivationPath: string; network: string; scriptType: 'p2wpkh' }
	| { kind: 'admin-wallet-receive'; index: number }

type UseVerifyOnDeviceReturn = {
	state: VerifyOnDeviceState
	/** Prompts the connected device through the boundary appropriate for this address. */
	verify(request: VerifyOnDeviceRequest): Promise<void>
	reset(): void
}

/**
 * Verify-on-device state machine (Phase 8, PRD §4.2 / §4.3.4.2): prompts the
 * connected hardware device to render an address so the signer can compare it
 * on-screen. The device returns the string it rendered; when `expectedAddress` is
 * provided the two are compared, so a device holding a different key lands on
 * `mismatch` instead of silently reading as success. A device rejection or timeout
 * lands on `failed`. Presentation only — never touches signing material.
 */
export function useVerifyOnDevice({ deviceType, expectedAddress }: Params): UseVerifyOnDeviceReturn {
	const [state, setState] = useState<VerifyOnDeviceState>({ status: 'idle' })

	const verify = useCallback(
		async (request: VerifyOnDeviceRequest) => {
			setState({ status: 'verifying' })
			const result =
				request.kind === 'admin-wallet-receive'
					? await verifyAdminWalletReceiveAddress(request.index)
					: await verifyAddressOnDevice({
							derivationPath: request.derivationPath,
							deviceType,
							scriptType: request.scriptType,
							network: request.network,
						})
			if (!result.ok) {
				setState({ status: 'failed', message: result.error })
				return
			}

			const shown = result.data
			if (expectedAddress && !matchesDeviceAddress(expectedAddress, shown)) {
				setState({ status: 'mismatch', address: shown })
				return
			}
			setState({ status: 'verified', address: shown })
		},
		[deviceType, expectedAddress],
	)

	const reset = useCallback(() => setState({ status: 'idle' }), [])

	return { state, verify, reset }
}

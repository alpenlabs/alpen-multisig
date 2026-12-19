import type { WalletAdapter } from '@/wallet/types.ts'
import type { ApiResult } from '@/types'
import type { MnemonicAdapter } from '@/wallet/mnemonic-adapter.ts'
import type { HwDeviceType } from '@/domain/admin-wallet/model/hw-device'

/**
 * Performs vendor-specific Admin Wallet session init after authentication.
 * - mnemonic: calls walletSessionInit with the mnemonic
 * - trezor/ledger: asks the native process to read and bind the device identity atomically
 * - mock: skips both inits
 *
 * Returns `ok: false` when session binding fails — callers must not proceed to broadcast.
 */
export async function initAdminWalletForAdapter(
	adapter: WalletAdapter,
	walletSessionInitHardware: (deviceType: HwDeviceType) => Promise<ApiResult<null>>,
	walletSessionInit: (input: { mnemonic: string }) => Promise<ApiResult<null>>,
): Promise<ApiResult<null>> {
	console.log('[admin-wallet] initAdminWalletForAdapter called, vendor:', adapter.vendor)

	if (adapter.vendor === 'mock') {
		return { ok: true, data: null }
	}

	if (adapter.vendor === 'mnemonic') {
		const mnemonicAdapter = adapter as unknown as MnemonicAdapter
		const result = await walletSessionInit({ mnemonic: mnemonicAdapter.getMnemonic() })
		console.log('[admin-wallet] mnemonic session init result:', result)
		if (!result.ok) {
			console.warn('[admin-wallet] session init failed:', result.error)
		}
		return result
	}

	if (adapter.vendor === 'trezor' || adapter.vendor === 'ledger') {
		const result = await walletSessionInitHardware(adapter.vendor)
		console.log('[admin-wallet] hardware session init result:', result)
		if (!result.ok) {
			console.warn('[admin-wallet] hardware session init failed:', result.error)
		}
		return result
	}

	return { ok: true, data: null }
}

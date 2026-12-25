import type { HwAddressEntry, WalletAccountInfo } from '@/wallet/types'
import type { HwWalletPhase } from '@/domain/connect-wallet/model/hw-wallet-connect.types'

export type ConnectWizardState = {
	phase: HwWalletPhase
	account: WalletAccountInfo | null
	selectedEntry: HwAddressEntry | null
}

/**
 * The wizard state that matches a session wallet: seeded past Connect signer when the session
 * already holds one, and back on Connect signer when it holds none.
 *
 * The session wallet is the source of truth. A wizard phase that outlives the wallet strands the
 * signer on a card for a device that is no longer connected — and since the header's Disconnect
 * only shows while that phase lasts, pressing it there looks like it does nothing.
 */
export function connectStateForWallet(wallet: WalletAccountInfo | null): ConnectWizardState {
	if (wallet === null) {
		return { phase: 'connect', account: null, selectedEntry: null }
	}
	return {
		phase: 'selected',
		account: wallet,
		selectedEntry: {
			index: 0,
			derivationPath: wallet.derivationPath,
			address: wallet.addressSample ?? '',
			publicKeyHex: wallet.publicKeyHex ?? '',
		},
	}
}

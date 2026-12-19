import assert from 'node:assert/strict'
import { initAdminWalletForAdapter } from '../session-provider-vendor-branch.ts'
import type { WalletAdapter } from '@/wallet/types.ts'
import type { ApiResult } from '@/types'

// Test Budget: 3 behaviors x 2 = 6 max. Using 3 focused tests.

const stubSignSighash = async () => ({
	publicKeyHex: '',
	signatureHex: '',
	signatureFormat: 'raw-ecdsa' as const,
})
const stubConnect = async () => ({ deviceLabel: 'stub', derivationPath: "m/44'/0'/0'" })
const stubDisconnect = async () => {}

// --- Behavior 1: HW vendors use the native atomic identity command ---

const trezorAdapter: WalletAdapter = {
	vendor: 'trezor',
	supportsSighashSigning: true,
	connect: stubConnect,
	disconnect: stubDisconnect,
	signSighash: stubSignSighash,
	getAccountXpub: async () => {
		throw new Error('renderer must not fetch the xpub during session initialization')
	},
	getMasterFingerprint: async () => {
		throw new Error('renderer must not fetch the fingerprint during session initialization')
	},
}

let hardwareCalledWith: 'trezor' | 'ledger' | null = null
const mockWalletSessionInitHardware = async (deviceType: 'trezor' | 'ledger'): Promise<ApiResult<null>> => {
	hardwareCalledWith = deviceType
	return { ok: true, data: null }
}
const mockWalletSessionInit = async (_input: { mnemonic: string }): Promise<ApiResult<null>> => {
	throw new Error('walletSessionInit must not be called for HW vendors')
}

await initAdminWalletForAdapter(trezorAdapter, mockWalletSessionInitHardware, mockWalletSessionInit)
assert.equal(hardwareCalledWith, 'trezor')
console.log('session-provider-vendor-branch: trezor calls walletSessionInitHardware OK')

// ledger same behavior
hardwareCalledWith = null
const ledgerAdapter: WalletAdapter = {
	vendor: 'ledger',
	supportsSighashSigning: true,
	connect: stubConnect,
	disconnect: stubDisconnect,
	signSighash: stubSignSighash,
}
await initAdminWalletForAdapter(ledgerAdapter, mockWalletSessionInitHardware, mockWalletSessionInit)
assert.equal(hardwareCalledWith, 'ledger')
console.log('session-provider-vendor-branch: ledger calls walletSessionInitHardware OK')

// --- Behavior 2: mnemonic vendor calls walletSessionInit (regression) ---

let mnemonicCalledWith: { mnemonic: string } | null = null
const mockWalletSessionInitForMnemonic = async (input: { mnemonic: string }): Promise<ApiResult<null>> => {
	mnemonicCalledWith = input
	return { ok: true, data: null }
}
const mockHardwareForMnemonic = async (_deviceType: 'trezor' | 'ledger'): Promise<ApiResult<null>> => {
	throw new Error('walletSessionInitHardware must not be called for mnemonic')
}

const mnemonicAdapter: WalletAdapter & { getMnemonic(): string } = {
	vendor: 'mnemonic',
	supportsSighashSigning: true,
	connect: stubConnect,
	disconnect: stubDisconnect,
	signSighash: stubSignSighash,
	getMnemonic: () => 'word1 word2 word3',
}
await initAdminWalletForAdapter(mnemonicAdapter, mockHardwareForMnemonic, mockWalletSessionInitForMnemonic)
assert.deepEqual(mnemonicCalledWith, { mnemonic: 'word1 word2 word3' }, 'mnemonic: walletSessionInit called')
console.log('session-provider-vendor-branch: mnemonic calls walletSessionInit OK')

// --- Behavior 3: mock vendor calls neither ---

let hardwareForMock = false
let sessionInitForMock = false
const mockAdapter: WalletAdapter = {
	vendor: 'mock',
	supportsSighashSigning: false,
	connect: stubConnect,
	disconnect: stubDisconnect,
	signSighash: stubSignSighash,
}
await initAdminWalletForAdapter(
	mockAdapter,
	async () => {
		hardwareForMock = true
		return { ok: true, data: null }
	},
	async () => {
		sessionInitForMock = true
		return { ok: true, data: null }
	},
)
assert.equal(hardwareForMock, false, 'mock: walletSessionInitHardware not called')
assert.equal(sessionInitForMock, false, 'mock: walletSessionInit not called')
console.log('session-provider-vendor-branch: mock vendor skips both inits OK')

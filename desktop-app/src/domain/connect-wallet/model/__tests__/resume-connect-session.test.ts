import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { connectStateForWallet } from '../resume-connect-session.ts'
import type { WalletAccountInfo } from '@/wallet/types'

const wallet: WalletAccountInfo = {
	deviceLabel: 'Software Wallet',
	derivationPath: "m/84'/1'/0'/0/0",
	addressSample: 'bc1qexampleadminidxxxxxxxxxxxxxxxxxxxxxx',
	publicKeyHex: '02' + 'ab'.repeat(32),
}

const seeded = connectStateForWallet(wallet)
assert.equal(seeded.phase, 'selected', 'a session wallet must open the wizard in the selected phase')
assert.equal(seeded.account, wallet)
assert.equal(seeded.selectedEntry?.index, 0)
assert.equal(seeded.selectedEntry?.derivationPath, wallet.derivationPath)
assert.equal(seeded.selectedEntry?.address, wallet.addressSample)
assert.equal(seeded.selectedEntry?.publicKeyHex, wallet.publicKeyHex)
console.log('connectStateForWallet: seeds the selected phase OK')

// No session wallet, no signer: the wizard goes back to Connect instead of stranding the user on
// a card for a device that is no longer connected, where Disconnect looks like it does nothing.
assert.deepEqual(connectStateForWallet(null), { phase: 'connect', account: null, selectedEntry: null })
console.log('connectStateForWallet: resets to connect without a wallet OK')

const here = dirname(fileURLToPath(import.meta.url))
const screensDir = join(here, '../../../../screens')
const walletConnect = readFileSync(join(screensDir, 'wallet-connect-screen.tsx'), 'utf8')
const hook = readFileSync(join(here, '../../hooks/use-hw-wallet-connect.ts'), 'utf8')
const hwConnect = readFileSync(join(here, '../../components/hw-wallet-connect.tsx'), 'utf8')

assert.ok(walletConnect.includes('existingWallet={wallet}'), 'connect screen must pass session wallet for rehydrate')
assert.ok(hook.includes('connectStateForWallet'), 'connect hook must derive its state from the session wallet')
assert.ok(hwConnect.includes('existingWallet'), 'HwWalletConnect must forward existingWallet')

// The reset is an effect, so only its dependency can be asserted from here: the hook has to
// re-run when the session wallet changes, or a cleared wallet never reaches the wizard.
assert.ok(hook.includes('}, [existingWallet])'), 'connect hook must reconcile when the session wallet changes')

const headerDisconnect = walletConnect.slice(
	walletConnect.indexOf('async function handleHeaderDisconnect'),
	walletConnect.indexOf('function handleSelectWalletMethod'),
)
assert.ok(headerDisconnect.length > 0, 'header disconnect handler must exist')
assert.ok(headerDisconnect.includes("setAuthorityStep('select-authority')"), 'disconnect must reset the authority step')
console.log('disconnect resets the authority step: OK')

console.log('All resume-connect-session tests passed.')

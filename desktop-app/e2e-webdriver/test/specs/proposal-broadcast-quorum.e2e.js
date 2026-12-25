import { DEMO_MNEMONIC, loginMnemonicToProposals } from '../helpers/login-mnemonic.mjs'
import {
	openWalletPanel,
	readReceiveAddress,
	fundAddressViaFaucet,
	mineRegtestBlocks,
	closeWalletPanel,
	triggerWalletSync,
	waitForWalletSyncDone,
} from '../helpers/wallet-panel.mjs'

describe('Strata Multisig proposal — broadcast after quorum', () => {
	it('prepares artifacts and shows the sent pair', async function () {
		this.timeout(300000)

		await loginMnemonicToProposals(DEMO_MNEMONIC)

		await $('//h1[contains(.,"Proposals")]').waitForDisplayed({ timeout: 60000 })

		await openWalletPanel()
		fundAddressViaFaucet(await readReceiveAddress(), '0.01')
		mineRegtestBlocks(2)
		await triggerWalletSync()
		await waitForWalletSyncDone()
		await closeWalletPanel()

		const broadcastBtn = await $('button[data-testid="e2e-proposal-broadcast-button"]')
		await broadcastBtn.waitForClickable({ timeout: 120000 })
		await broadcastBtn.click()
		await $('//h1[contains(.,"Send proposal")]').waitForDisplayed({ timeout: 60000 })
		const confirmBtn = await $('button[data-testid="e2e-broadcast-confirm"]')
		await confirmBtn.waitForClickable({
			timeout: 180000,
			timeoutMsg:
				'Confirm & Send should enable without re-entering the screen once the funding card picks up the synced balance',
		})

		await confirmBtn.click()
		const done = await $('[data-testid="e2e-broadcast-done-banner"]')
		await done.waitForDisplayed({ timeout: 120000 })
		const text = await done.getText()
		expect(text).toMatch(/Commit TXID\s+[a-f0-9]{64}/i)
		expect(text).toMatch(/Reveal TXID\s+[a-f0-9]{64}/i)
		const bodyText = await $('body').getText()
		const devicePromptPatterns = [/confirm on device/i, /connect your.*hardware/i]
		for (const pattern of devicePromptPatterns) {
			if (pattern.test(bodyText)) {
				throw new Error(`Device prompt found: "${pattern.source}" should not appear in mnemonic flow`)
			}
		}
	})
})

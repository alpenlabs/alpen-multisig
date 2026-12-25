import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import type { AsmOwnSend } from '@/types/asm-admin'
import { BroadcastFundingSignerBanner } from './broadcast-funding-signer-banner'
import { SendResultCard } from './send-result-card'

const send: AsmOwnSend = {
	commitTxid: 'commit-id',
	revealTxid: 'reveal-id',
	childTxid: 'fee-id',
	commit: { status: 'mined', height: 42 },
	reveal: { status: 'mempool' },
	child: { status: 'mempool' },
	canRaise: true,
	packageRefused: false,
	checkedAtUnixSeconds: 123,
	saveBundle: false,
}

for (const vendor of ['ledger', 'trezor'] as const) {
	for (const raising of [false, true]) {
		const banner = renderToStaticMarkup(
			<BroadcastFundingSignerBanner backendSignerKind="hardware" connectVendor={vendor} raising={raising} />,
		)

		assert.equal(banner.includes('asks twice'), !raising)
		assert.equal(banner.includes('once on your device'), raising)
	}
}

for (const saveBundle of [false, true]) {
	const html = renderToStaticMarkup(<SendResultCard result={{ ...send, saveBundle }} onBack={() => {}} />)

	assert.equal(html.includes('Save the bundle file'), saveBundle)
	assert.ok(html.includes('>Sent<'))
	assert.ok(html.includes('Last checked ' + new Date(123000).toLocaleString()))
	assert.ok(html.includes('Mined in block 42'))
	assert.ok(html.includes('In the mempool'))
	assert.ok(html.includes('fee-id'))
	assert.ok(!html.includes('Send failed'))
}

const raised = renderToStaticMarkup(<SendResultCard result={send} raising onBack={() => {}} />)
assert.ok(raised.includes('Fee raised'))

const uncertain: AsmOwnSend = { ...send, child: { status: 'unknown', reason: 'No answer' }, childTxid: null }
const result = renderToStaticMarkup(<SendResultCard result={uncertain} raising onBack={() => {}} />)
assert.ok(result.includes('Unknown — No answer'))
assert.ok(!result.includes('Fee transaction TXID'))
assert.ok(!result.includes('Fee raised'))
assert.ok(!result.includes('Not in the mempool'))

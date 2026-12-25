import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { FeeRateSelector } from './fee-rate-selector'

const preview = {
	bundleId: 'action',
	commitVbytes: 153,
	revealVbytes: 230,
	commitAddress: 'address',
	commitAmountSats: 1_731,
	commitFeeSats: 154,
	revealFeeSats: 231,
	childFeeSats: 170,
	childVbytes: 169,
	totalFeeSats: 555,
	feeRateSatPerKvb: 1_001,
}

const raise = {
	bundleId: 'action',
	revealTxid: 'reveal',
	previousChildTxid: 'old',
	previousFeeSats: 170,
	minimumFeeSats: 339,
	childFeeSats: 339,
	childVbytes: 169,
	inputCount: 2,
	outputSats: 811,
	commitMined: true,
	feeRateSatPerKvb: 1_001,
}

for (const [bundle, unavailable, expected] of [
	[preview, false, ['555 sats', '154 sats', '231 sats', 'Fee transaction', '170 sats']],
	[raise, false, ['Previous fee', '170 sats', 'Minimum fee', '339 sats', 'New fee', '811 sats']],
	[{ ...raise, previousChildTxid: null, previousFeeSats: 0 }, false, ['Minimum fee', 'New fee']],
	[null, false, ['Updating…']],
	[null, true, ['Unavailable']],
	[{ ...preview, feeRateSatPerKvb: 1_000 }, false, ['Updating…']],
	[{ ...raise, feeRateSatPerKvb: 1_000 }, false, ['Updating…']],
	[{ ...raise, feeRateSatPerKvb: 1_000 }, true, ['Unavailable']],
] as const) {
	const html = renderToStaticMarkup(
		<FeeRateSelector
			preview={bundle}
			unavailable={unavailable}
			presets={{
				fast: { satPerKvb: 1_200, targetBlocks: 1, marginPct: 20 },
				medium: { satPerKvb: 1_100, targetBlocks: 6, marginPct: 10 },
				slow: { satPerKvb: 1_100, targetBlocks: 12, marginPct: 5 },
				minRelaySatPerKvb: 1_000,
				maxSatPerKvb: 10_000_000,
				source: 'node',
				estimatedAtMs: 1_700_000_000_000,
				commitDustSats: 1_500,
			}}
			selection={{ kind: 'custom', satPerKvb: 1_001 }}
			onSelectPreset={() => {}}
			onSetCustomRate={() => {}}
		/>,
	)

	assert.ok(html.includes('1.001 sat/vB'))
	for (const text of expected) assert.ok(html.includes(text), text)

	assert.equal(html.includes('555 sats'), bundle === preview)
	assert.equal(html.includes('Previous fee'), bundle === raise)
	assert.equal(html.includes('Updating…'), !unavailable && bundle?.feeRateSatPerKvb !== 1_001)
	assert.ok(!html.includes('Reveal change'))
}

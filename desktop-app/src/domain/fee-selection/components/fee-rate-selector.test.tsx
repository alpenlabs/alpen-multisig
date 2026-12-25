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

for (const [bundle, unavailable, expected] of [
	[preview, false, '385 sats'],

	[null, false, 'Updating…'],
	[null, true, 'Unavailable'],
	[{ ...preview, feeRateSatPerKvb: 1_000 }, false, 'Updating…'],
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
	assert.ok(html.includes(expected))
	assert.equal(html.includes('385 sats'), bundle === preview)
}

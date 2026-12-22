import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { FeeRateSelector } from './fee-rate-selector'

const preview = {
	actionId: 'action',
	commitAddress: 'address',
	commitAmountSats: 1_731,
	commitFeeSats: 154,
	revealFeeSats: 231,
	feeRateSatPerKvb: 1_001,
}

for (const [bundle, expected] of [
	[preview, '385 sats'],
	[{ ...preview, commitFeeSats: null }, 'Not enough for the fee and change. Add funds or choose another fee rate.'],
	[{ ...preview, feeRateSatPerKvb: 1_000 }, 'Updating…'],
] as const) {
	const html = renderToStaticMarkup(
		<FeeRateSelector
			preview={bundle}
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

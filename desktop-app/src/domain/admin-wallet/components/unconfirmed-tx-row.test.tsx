import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { composeUnconfirmedTxRows } from '../model/compose-unconfirmed-tx-rows'
import { UnconfirmedTxRow } from './unconfirmed-tx-row'

for (const isRbfSignaling of [false, true]) {
	const [row] = composeUnconfirmedTxRows([
		{
			txid: 'a'.repeat(64),
			sentSats: 100_000,
			receivedSats: 90_000,
			netSats: -10_000,
			feeSats: 155,
			feeRateSatPerKvb: 1_000,
			vsizeVbytes: 155,
			isRbfSignaling,
			lastSeenSecs: null,
		},
	])
	const html = renderToStaticMarkup(
		<UnconfirmedTxRow row={row} isWatchOnly={false} isBumpOpen={false} onToggleBump={() => {}} />,
	)

	assert.equal(html.includes('Bump fee'), isRbfSignaling)
}

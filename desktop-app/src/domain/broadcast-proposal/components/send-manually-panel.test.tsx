import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { deriveBroadcastError } from '../model/broadcast-proposal'
import { SendManuallyPanel } from './send-manually-panel'

const commitTxHex = '0100aa'
const revealTxHex = '0200bb'

for (const code of [
	'broadcast_unavailable',
	'broadcast_rejected',
	'broadcast_uncertain',
	'reveal_not_broadcast',
	'unknown_error',
]) {
	const error = deriveBroadcastError(JSON.stringify({ code, message: 'Broadcast failed', commitTxHex, revealTxHex }))
	const html = renderToStaticMarkup(<SendManuallyPanel error={error} />)

	assert.ok(html.includes('Send manually'))
	assert.ok(html.includes('A new send pays for a second commit.'))
	assert.ok(html.includes(commitTxHex))
	assert.ok(html.includes(revealTxHex))
	assert.equal(renderToStaticMarkup(<SendManuallyPanel error={{ ...error, revealTxHex: undefined }} />), '')
	assert.equal(renderToStaticMarkup(<SendManuallyPanel error={{ ...error, commitTxHex: undefined }} />), '')
}

import assert from 'node:assert/strict'
import { renderToStaticMarkup } from 'react-dom/server'
import { broadcastFailure } from '../model/broadcast-proposal'
import { SendManuallyPanel } from './send-manually-panel'

const commitTxHex = '0100aa'
const revealTxHex = '0200bb'
const childTxHex = '0300cc'

assert.equal(broadcastFailure('Insufficient funds'), null)
const code = 'broadcast_failed'
assert.equal(broadcastFailure(JSON.stringify({ code, message: 'Failed', commitTxHex })), null)
const error = broadcastFailure(
	JSON.stringify({ code, message: 'Broadcast failed', commitTxHex, revealTxHex, childTxHex }),
)
assert.ok(error)
const html = renderToStaticMarkup(<SendManuallyPanel error={error} />)

assert.ok(html.includes('Send manually'))
assert.ok(html.includes('A new send pays for a second commit.'))
assert.ok(html.includes(commitTxHex))
assert.ok(html.includes(revealTxHex))
assert.ok(html.includes(childTxHex))

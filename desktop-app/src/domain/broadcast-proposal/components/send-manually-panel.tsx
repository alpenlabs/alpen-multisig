import { HexCopyRow } from './hex-copy-row'
import type { BroadcastError } from '../model/broadcast-proposal'

export function SendManuallyPanel({ error }: { error: BroadcastError }) {
	if (!error.commitTxHex || !error.revealTxHex) return null

	return (
		<div className="space-y-3 rounded-lg border border-[#e5e7eb] bg-[#f9fafb] p-4">
			<p className="m-0 text-body-sm font-medium text-[#111827]">Send manually</p>
			<p className="m-0 text-label text-[#6b7280]">
				Send these raw transactions first. A new send pays for a second commit. Use{' '}
				<code className="font-mono text-mono-sm">sendrawtransaction</code> on any Bitcoin node. Send the commit, then
				the reveal. If the node already has the commit, send just the reveal.
			</p>
			<HexCopyRow label="Commit TX (send first)" value={error.commitTxHex} />
			<HexCopyRow label="Reveal TX (send second)" value={error.revealTxHex} />
		</div>
	)
}

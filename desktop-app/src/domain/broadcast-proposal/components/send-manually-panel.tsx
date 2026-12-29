import { HexCopyRow } from './hex-copy-row'
import type { AsmBroadcastFailure } from '@/types/asm-admin'

export function SendManuallyPanel({ error }: { error: AsmBroadcastFailure }) {
	if (!error.commitTxHex || !error.revealTxHex || !error.childTxHex) return null

	return (
		<div className="space-y-3 rounded-lg border border-[#e5e7eb] bg-[#f9fafb] p-4">
			<p className="m-0 text-body-sm font-medium text-[#111827]">Send manually</p>
			<p className="m-0 text-label text-[#6b7280]">
				Send these raw transactions first. A new send pays for a second commit. Use{' '}
				<code className="font-mono text-mono-sm">sendrawtransaction</code> on any Bitcoin node. Send the commit, then
				the reveal, then the fee transaction. Skip transactions the node already has. If the node refuses the reveal for
				its fee, use <code className="font-mono text-mono-sm">submitpackage</code> with the reveal and fee transaction
				together.
			</p>
			<HexCopyRow label="Commit TX (send first)" value={error.commitTxHex} />
			<HexCopyRow label="Reveal TX (send second)" value={error.revealTxHex} />
			<HexCopyRow label="Fee transaction (send third)" value={error.childTxHex} />
		</div>
	)
}

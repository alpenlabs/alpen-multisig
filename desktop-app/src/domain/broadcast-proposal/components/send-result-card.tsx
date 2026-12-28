import type { AsmBroadcastFailure, AsmTxids } from '@/types/asm-admin'
import { HexCopyRow } from './hex-copy-row'
import { SendManuallyPanel } from './send-manually-panel'

type Props = { result: AsmTxids; onBack: () => void } | { error: string | AsmBroadcastFailure }

export function SendResultCard(props: Props) {
	const sent = 'result' in props
	return (
		<div
			className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm"
			data-testid={sent ? 'e2e-broadcast-done-banner' : undefined}
		>
			<div className="border-b border-[#f3f4f6] px-6 py-4">
				<h3 className="m-0 text-body-lg font-semibold text-[#111827]">{sent ? 'Sent' : 'Send failed'}</h3>
			</div>
			<div className="space-y-3 p-6">
				{sent ? (
					<>
						<HexCopyRow label="Commit TXID" value={props.result.commitTxid} />
						<HexCopyRow label="Reveal TXID" value={props.result.revealTxid} />
						<button
							type="button"
							className="mt-3 inline-flex items-center rounded-md border border-[#065f46] bg-white px-3 py-1.5 text-label font-medium text-[#065f46] transition hover:bg-[#f0fdf4]"
							onClick={props.onBack}
						>
							Back to proposals
						</button>
					</>
				) : (
					<>
						<div role="alert" className="rounded-lg border border-danger-border bg-danger-surface px-4 py-3">
							<p className="m-0 text-body-sm text-danger-strong">
								{typeof props.error === 'string' ? props.error : props.error.message}
							</p>
						</div>
						{typeof props.error !== 'string' && <SendManuallyPanel error={props.error} />}
					</>
				)}
			</div>
		</div>
	)
}

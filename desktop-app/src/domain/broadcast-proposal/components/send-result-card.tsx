import { Link } from 'react-router-dom'
import type { AsmBroadcastFailure, AsmDelivery, AsmOwnSend } from '@/types/asm-admin'
import { HexCopyRow } from './hex-copy-row'
import { SendManuallyPanel } from './send-manually-panel'

type Props =
	| { result: AsmOwnSend; onBack?: () => void; raising?: boolean }
	| { error: string | AsmBroadcastFailure; raising: boolean }

function deliveryText(delivery: AsmDelivery) {
	switch (delivery.status) {
		case 'mempool':
			return 'In the mempool'
		case 'missing':
			return 'Not in the mempool'
		case 'mined':
			return 'Mined in block ' + delivery.height
		case 'refused':
			return 'Refused — ' + delivery.reason
		case 'unknown':
			return 'Unknown — ' + delivery.reason
	}
}

function Transaction({ label, delivery }: { label: string; delivery: AsmDelivery }) {
	return (
		<div className="flex items-start justify-between gap-4 py-2">
			<dt className="shrink-0 font-medium">{label}</dt>
			<dd
				className={
					'min-w-0 text-right wrap-anywhere ' +
					(delivery.status === 'refused' ? 'text-danger-strong' : 'text-[#374151]')
				}
			>
				{deliveryText(delivery)}
			</dd>
		</div>
	)
}

export function SendResultCard(props: Props) {
	const send = 'result' in props ? props.result : null
	const error = 'error' in props ? props.error : send?.failure
	const onBack = 'result' in props ? props.onBack : undefined
	const uncertain = send && [send.commit, send.reveal, send.child].some(({ status }) => status === 'unknown')
	const accepted =
		send &&
		!error &&
		[send.commit, send.reveal, send.child].every(({ status }) => status === 'mempool' || status === 'mined')
	let title = 'Your send'

	if (uncertain) {
		title = 'Not confirmed yet'
	} else if (error) {
		title = props.raising ? 'Could not raise fee' : 'Send failed'
	} else if (onBack && accepted) {
		title = props.raising ? 'Fee raised' : 'Sent'
	} else if (onBack) {
		title = props.raising ? 'Fee change result' : 'Send result'
	}

	return (
		<div
			className="overflow-hidden rounded-xl border border-[#e5e7eb] bg-white shadow-sm"
			data-testid={onBack && accepted ? 'e2e-broadcast-done-banner' : undefined}
		>
			<div className="flex flex-wrap items-center justify-between gap-2 border-b border-[#f3f4f6] px-6 py-4">
				<h3 className="m-0 text-body-lg font-semibold text-[#111827]">{title}</h3>
				{send && (
					<span className="text-label text-[#6b7280]">
						Last checked {new Date(send.checkedAtUnixSeconds * 1000).toLocaleString()}
					</span>
				)}
			</div>
			<div className="space-y-3 px-6 py-4">
				{onBack && send?.saveBundle && (
					<p
						role="alert"
						className="rounded-lg border border-accent-border bg-highlight-surface px-4 py-3 text-body-sm text-emphasis"
					>
						The coordinator did not confirm the reveal. Save the bundle file before closing the app.
					</p>
				)}
				{send && (
					<>
						<dl className="divide-y divide-[#f3f4f6] text-body-sm text-[#111827]">
							<Transaction label="Commit" delivery={send.commit} />
							<Transaction label="Reveal" delivery={send.reveal} />
							<Transaction label="Fee transaction" delivery={send.child} />
						</dl>
						<details open={!!onBack}>
							<summary className="cursor-pointer text-label font-medium text-[#374151]">Transaction IDs</summary>
							<div className="mt-3 space-y-3">
								<HexCopyRow label="Commit TXID" value={send.commitTxid} />
								<HexCopyRow label="Reveal TXID" value={send.revealTxid} />
								{send.childTxid && <HexCopyRow label="Fee transaction TXID" value={send.childTxid} />}
							</div>
						</details>
					</>
				)}
				{error && (
					<>
						{uncertain ? (
							<p role="status" className="m-0 text-body-sm text-[#374151]">
								The app will keep trying while this bundle is Approved.
							</p>
						) : (
							<div role="alert" className="rounded-lg border border-danger-border bg-danger-surface px-4 py-3">
								<p className="m-0 text-body-sm text-danger-strong">
									{typeof error === 'string' ? error : error.message}
								</p>
							</div>
						)}
						{typeof error !== 'string' && <SendManuallyPanel error={error} />}
					</>
				)}
				{onBack ? (
					<button
						type="button"
						className="rounded-md border border-[#d1d5db] px-3 py-1.5 text-label font-medium text-[#374151] hover:bg-[#f9fafb]"
						onClick={onBack}
					>
						Back to bundle
					</button>
				) : (
					send?.canRaise && (
						<Link
							to={'broadcast?raise=' + encodeURIComponent(send.revealTxid)}
							className="block rounded-xl bg-[#111827] px-4 py-2.5 text-center text-body font-medium text-white transition hover:bg-black"
						>
							Raise fee
						</Link>
					)
				)}
			</div>
		</div>
	)
}

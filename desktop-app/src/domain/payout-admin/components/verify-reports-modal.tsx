import { useState } from 'react'
import { Button } from '@/components/button'
import type { PayoutPendingReports } from '@/api/payout-admin'
import { PayoutModal } from './payout-modal'
import { Alert } from './payout-ui'

type Props = {
	error: string | null
	/** Resolves to the check result, or null when the check failed. */
	onVerify: (text: string) => Promise<PayoutPendingReports | null>
	/** Opens the Block payouts page with the claims that no pending bundle holds. */
	onBlockPayouts: (text: string, result: PayoutPendingReports) => void
	onClose: () => void
}

/** "Verify false-claim reports" on the Pending tab: one paste can verify transactions in several bundles. */
export function VerifyReportsModal({ error, onVerify, onBlockPayouts, onClose }: Props) {
	const [text, setText] = useState('')
	const [result, setResult] = useState<PayoutPendingReports | null>(null)
	const valid = result?.reports.filter((report) => report.verdict === 'valid').length ?? 0
	const excluded = result?.reports.filter((report) => report.verdict !== 'valid') ?? []

	async function handleVerify() {
		// PRD 6.b.5.a: the result stays until the user closes the dialog.
		setResult(await onVerify(text))
	}

	return (
		<PayoutModal onClose={onClose}>
			<h2 className="m-0 font-display text-display-sm font-normal text-[#0a0a0a]">Verify false-claim reports</h2>
			<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
				Paste one or more false-claim reports. Every pending transaction whose claims they cover becomes verified.
				Claims that no pending bundle holds can be blocked in a new bundle.
			</p>
			<textarea
				aria-label="False-claim report JSONs"
				className="mt-4 h-36 w-full resize-none rounded-xl border border-[#e5e7eb] bg-bg-base px-4 py-3 font-mono text-label text-[#0a0a0a] outline-none transition focus:border-[#0a0a0a] focus:bg-white"
				placeholder="Paste one or more false-claim report JSONs"
				value={text}
				onChange={(event) => setText(event.target.value)}
				readOnly={result !== null}
				spellCheck={false}
			/>
			{error && <Alert kind="error">{error}</Alert>}
			{result && (
				<Alert kind={valid === 0 ? 'warning' : 'success'}>
					<p className="m-0">
						{result.reports.length} {result.reports.length === 1 ? 'claim' : 'claims'} checked: {valid} valid,{' '}
						{excluded.length} not included
						{0 < result.malformed.length &&
							`, ${result.malformed.length} ${result.malformed.length === 1 ? 'false-claim report' : 'false-claim reports'} could not be read`}
						. {result.newlyVerified} newly verified.
					</p>
					{0 < excluded.length + result.malformed.length && (
						<ul className="m-0 mt-1 list-disc pl-5">
							{result.malformed.map((report) => (
								<li key={`unreadable-${report.position}`}>
									False-claim report {report.position} could not be read: {report.error}
								</li>
							))}
							{excluded.map((report, index) => (
								<li key={`${report.newClaimAdminPayoutOutpoint}-${index}`}>
									<span className="font-mono text-label">
										{report.newClaimAdminPayoutOutpoint ?? `Contest ${report.report.contestTxids[0]}`}
									</span>
									<span className="block">
										{report.verdict === 'spent' ? 'Already spent in a block. ' : ''}
										{report.reasons.join('; ')}
									</span>
								</li>
							))}
						</ul>
					)}
				</Alert>
			)}
			{result && 0 < result.leftovers.length && (
				<Alert kind="warning">
					<p className="m-0 font-semibold">Imported reports found – new payouts to block.</p>
				</Alert>
			)}
			<div className="mt-4 flex justify-end gap-2">
				{result ? (
					<>
						<Button size="sm" variant={0 < result.leftovers.length ? 'secondary' : 'primary'} onClick={onClose}>
							Close
						</Button>
						{0 < result.leftovers.length && (
							<Button size="sm" onClick={() => onBlockPayouts(text, result)}>
								Block payouts
							</Button>
						)}
					</>
				) : (
					<>
						<Button size="sm" variant="secondary" onClick={onClose}>
							Cancel
						</Button>
						<Button size="sm" disabled={!text.trim()} onClick={() => void handleVerify()}>
							Verify
						</Button>
					</>
				)}
			</div>
		</PayoutModal>
	)
}

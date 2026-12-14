import { SignBlockPayouts } from './sign-block-payouts'
import type { TransactionSigningProps } from '../hooks/use-transaction-review'
import { Button } from '@/components/button'
import { CopyButton } from '@/components/copy-button'
import type { PendingBlockPayoutsTx } from '../model/payout-admin.types'
import { Alert, KeyValue } from './payout-ui'
import { canSign as signable, truncate, verificationLabel } from '../model/payout-mapping'

type Props = {
	tx: PendingBlockPayoutsTx
	bundleId: string
	open: boolean
	onToggle: () => void
	signingProps: TransactionSigningProps
	onPasteSignatures: () => void
	onCopySignatures: () => void
	onExportTransaction: () => void
	onRebroadcast: () => void
}

/** Column widths shared by the header and every row of a bundle in the pending list. */
export const PENDING_COLUMNS = 'grid grid-cols-[7.5rem_minmax(0,1fr)_4.5rem_5.5rem_9.5rem] items-center gap-x-4'

export function PendingTransactionRow({
	tx,
	bundleId,
	open,
	onToggle,
	signingProps,
	onPasteSignatures,
	onCopySignatures,
	onExportTransaction,
	onRebroadcast,
}: Props) {
	const broadcast = tx.broadcast !== null
	// A broadcast transaction offers "Rebroadcast" in place of "Sign"; a fully signed one waits for its broadcast.
	const canSign = signable(tx)
	const sharesFeeCoin = tx.sharesInput && !tx.inputs.some((input) => input.isConflicting)

	return (
		<div className={`border-t border-[#f3f4f6] first:border-t-0 ${tx.verified ? '' : 'bg-danger-surface'}`}>
			<div className={`${PENDING_COLUMNS} px-5 py-2.5 text-body-sm text-[#0a0a0a]`}>
				<span className={tx.verified ? 'font-medium text-[#059669]' : 'font-medium text-danger-deep'}>
					{verificationLabel(tx)}
				</span>
				<span className="flex min-w-0 items-center gap-1">
					<span title={tx.id} className="truncate font-mono font-medium">
						{truncate(tx.id, 12, 6)}
					</span>
					<CopyButton text={tx.id} variant="icon" />
				</span>
				<span title={tx.sharesInput ? 'An input is also in another pending transaction.' : undefined}>
					{tx.claimInputCount}
					{tx.sharesInput && ' ⚠'}
				</span>
				<span className={tx.signaturesRequired <= tx.adminsSigned ? 'font-medium text-[#059669]' : ''}>
					{tx.adminsSigned} / {tx.signaturesRequired}
				</span>
				<span className="flex items-center justify-end gap-2">
					{broadcast && (
						<Button size="sm" variant="secondary" onClick={onRebroadcast}>
							Rebroadcast
						</Button>
					)}
					{!broadcast && tx.signedByCurrentUser && !canSign && (
						<span className="whitespace-nowrap font-medium text-[#059669]">Signed ✓</span>
					)}
					{canSign && !open && (
						<Button
							size="sm"
							disabled={!tx.verified}
							title={tx.verified ? undefined : 'Verify the false-claim reports of this transaction first.'}
							onClick={onToggle}
						>
							Sign
						</Button>
					)}
					<Button size="sm" variant="ghost" aria-expanded={open} onClick={onToggle}>
						{open ? 'Hide' : 'Details'}
					</Button>
				</span>
			</div>

			{!tx.verified && canSign && (
				<p className="m-0 px-5 pb-2 text-danger-deep">
					Sign stays grayed out until "Verify false-claim reports" checks reports for every claim of this transaction.
				</p>
			)}

			{tx.broadcast?.error && (
				<div className="px-5 pb-2">
					<Alert kind="error">Not broadcast: {tx.broadcast.error}</Alert>
				</div>
			)}

			{open && (
				<div className="mx-5 mb-3 rounded-lg border border-[#e5e7eb] border-t-2 border-t-[#0a0a0a] bg-bg-base px-4 py-3">
					<KeyValue label="Transaction ID" mono>
						{tx.id}
					</KeyValue>
					<p className="m-0 mb-1 mt-3 text-body-sm font-semibold text-[#0a0a0a]">Claim inputs</p>
					<ol className="m-0 list-decimal pl-6 font-mono text-label leading-5 text-[#374151]">
						{tx.inputs.map((input) => (
							<li key={input.outpoint} className="py-0.5">
								<span className="wrap-anywhere">{input.outpoint}</span>
								<span className={`ml-2 font-sans ${input.verified ? 'text-[#059669]' : 'text-danger-deep'}`}>
									{input.verified ? 'Verified' : 'Unverified'}
								</span>
								{input.isConflicting && (
									<span className="block font-sans text-emphasis">⚠ Also in another pending transaction</span>
								)}
							</li>
						))}
					</ol>
					{sharesFeeCoin && (
						<p className="m-0 mt-2 text-body-sm text-emphasis">⚠ A fee coin is also in another pending transaction.</p>
					)}
					<div className="mt-3 flex flex-wrap gap-2">
						<Button size="sm" variant="secondary" onClick={onCopySignatures}>
							Copy signatures
						</Button>
						<Button size="sm" variant="secondary" onClick={onPasteSignatures}>
							Paste signatures
						</Button>
						{tx.fullySigned && (
							<Button size="sm" variant="secondary" onClick={onExportTransaction}>
								Export transaction
							</Button>
						)}
					</div>
					{tx.verified && canSign && (
						<SignBlockPayouts transactionId={tx.id} pendingBundleId={bundleId} {...signingProps} />
					)}
				</div>
			)}
		</div>
	)
}

import { useRef } from 'react'
import { Button } from '@/components/button'
import type { PayoutAdminHook, Tab } from '../hooks/use-payout-admin'
import { PendingTransactionsList } from './pending-transactions-list'
import { PastTransactionsList } from './past-transactions-list'
import { PasteSignaturesModal } from './paste-signatures-modal'
import { CreateBlockPayouts } from './create-block-payouts'
import { VerifyReportsModal } from './verify-reports-modal'
import { Alert } from './payout-ui'

export function PayoutAdminDashboard({ hook }: { hook: PayoutAdminHook }) {
	const {
		activeTab,
		pendingBundles,
		pastTxs,
		hasConflicts,
		activeModal,
		toast,
		toSign,
		setActiveTab: onTabChange,
		openPasteModal,
		openCreateModal,
		closeModal,
		handlePasteSignatures,
		handleCopySignatures,
		handleRebroadcast,
	} = hook
	const bundleInput = useRef<HTMLInputElement>(null)
	const paste = activeModal?.kind === 'paste' ? activeModal : null
	const tabs: { id: Tab; label: string }[] = [
		{ id: 'pending', label: 0 < toSign ? `Pending (${toSign} to sign)` : 'Pending' },
		{ id: 'past', label: 'Past' },
	]

	const toastBox = toast && (
		<div
			className="fixed bottom-6 left-1/2 z-[60] -translate-x-1/2 rounded-xl border border-[#e5e7eb] bg-white px-5 py-3 text-body-sm font-medium text-[#0a0a0a] shadow-lg"
			role="status"
			aria-live="polite"
		>
			{toast}
		</div>
	)

	if (activeModal?.kind === 'create') {
		return (
			<>
				<CreateBlockPayouts hook={hook} />
				{toastBox}
			</>
		)
	}

	return (
		<section className="mx-auto w-full max-w-200">
			{/* Page header */}
			<div className="mb-5 flex items-end justify-between gap-4">
				<h1 className="m-0 font-display text-display-md font-normal leading-[1.2] tracking-[-0.005em] text-[#0a0a0a]">
					Payout Admin
				</h1>
				<div className="flex shrink-0 items-center gap-2">
					<input
						ref={bundleInput}
						type="file"
						accept=".json,application/json"
						className="hidden"
						onChange={(event) => {
							const file = event.target.files?.[0]

							if (file) void hook.importBundle(file)

							event.target.value = ''
						}}
					/>
					<Button size="sm" variant="secondary" onClick={() => bundleInput.current?.click()}>
						Import bundle
					</Button>
					<Button size="sm" onClick={openCreateModal}>
						<span aria-hidden="true">+</span>
						Block payouts
					</Button>
				</div>
			</div>

			{hook.error && activeModal === null && (
				<Alert kind="error" onDismiss={hook.dismissError}>
					{hook.error}
				</Alert>
			)}
			{hook.stale && <Alert kind="warning">Pending and Past are stale. The refresh failed.</Alert>}
			{hook.syncError && <Alert kind="warning">Synchronization with the coordinator failed: {hook.syncError}</Alert>}
			{0 < hook.refused.length && (
				<Alert kind="warning">
					<ul className="m-0 list-disc pl-5">
						{hook.refused.map((reason) => (
							<li key={reason}>{reason}</li>
						))}
					</ul>
				</Alert>
			)}

			{/* Tabs */}
			<div className="mb-4 flex gap-1 border-b border-[#e5e7eb]" role="tablist">
				{tabs.map(({ id, label }) => (
					<button
						key={id}
						type="button"
						role="tab"
						aria-selected={activeTab === id}
						className={`-mb-px border-b-2 px-4 py-2 text-body-sm transition ${
							activeTab === id
								? 'border-[#0a0a0a] font-semibold text-[#0a0a0a]'
								: 'border-transparent font-medium text-[#6b7280] hover:text-[#0a0a0a]'
						}`}
						onClick={() => onTabChange(id)}
					>
						{label}
					</button>
				))}
			</div>

			{activeTab === 'pending' && (
				<div className="mb-3 flex justify-end">
					<Button size="sm" variant="secondary" onClick={hook.openVerifyModal}>
						Verify false-claim reports
					</Button>
				</div>
			)}
			{activeTab === 'pending' && 0 < hook.hidden && (
				<Alert kind="warning">
					{hook.hidden} pending block payouts transaction(s) do not match your payout configuration and are hidden.
				</Alert>
			)}
			{/* Tab content */}
			{activeTab === 'pending' ? (
				<PendingTransactionsList
					bundles={pendingBundles}
					hasConflicts={hasConflicts}
					signingProps={{
						handleError: hook.handleError,
						run: hook.run,
						signingTransaction: hook.signingTransaction,
						onSign: hook.signPending,
					}}
					onPasteSignatures={openPasteModal}
					onCopySignatures={handleCopySignatures}
					onExportTransaction={hook.exportTransaction}
					onRebroadcast={handleRebroadcast}
					onExportBundle={hook.exportBundle}
				/>
			) : (
				<PastTransactionsList txs={pastTxs} />
			)}

			{/* Modals */}

			{paste && (
				<PasteSignaturesModal
					txId={paste.txId}
					error={hook.error}
					onSubmit={(txId, text) => handlePasteSignatures(paste.bundleId, txId, text)}
					onClose={closeModal}
				/>
			)}

			{activeModal?.kind === 'verify' && (
				<VerifyReportsModal
					error={hook.error}
					onVerify={hook.handleVerifyReports}
					onBlockPayouts={hook.openLeftovers}
					onClose={closeModal}
				/>
			)}

			{toastBox}
		</section>
	)
}

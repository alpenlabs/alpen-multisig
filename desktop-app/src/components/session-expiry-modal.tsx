import { useCallback, useEffect, useState } from 'react'
import { AccessibleDialog } from '@/components/accessible-dialog'
import { useAsm } from '@/hooks/use-asm'
import { useSession } from '@/hooks/use-session'

const WARNING_THRESHOLD_MS = 2 * 60 * 1000

export function SessionExpiryModal() {
	const { remainingMs, sessionTimeLabel, wallet, extendOrchestratorSession } = useSession()
	const { refresh } = useAsm()
	const [dismissed, setDismissed] = useState(false)
	const [isExtending, setIsExtending] = useState(false)
	const [extendError, setExtendError] = useState<string | null>(null)

	const isActive = wallet !== null
	const shouldShow = isActive && 0 < remainingMs && remainingMs <= WARNING_THRESHOLD_MS && !dismissed

	useEffect(() => {
		if (WARNING_THRESHOLD_MS < remainingMs) {
			setDismissed(false)
			setExtendError(null)
		}
	}, [remainingMs])

	const handleDismiss = useCallback(() => {
		setDismissed(true)
	}, [])

	const handleExtend = useCallback(async () => {
		setIsExtending(true)
		setExtendError(null)
		try {
			await extendOrchestratorSession()
			setDismissed(true)
		} catch (e) {
			setExtendError(String(e))
		} finally {
			setIsExtending(false)
			void refresh()
		}
	}, [extendOrchestratorSession, refresh])

	return (
		<AccessibleDialog
			isOpen={shouldShow}
			onClose={handleDismiss}
			title="Session expiring soon"
			panelClassName="relative w-full max-w-md rounded-xl border border-accent-border bg-white p-6 shadow-lg"
		>
			<p className="m-0 mt-2 text-body-sm text-[#6b7280]">
				Your session expires in <span className="font-semibold text-emphasis-soft">{sessionTimeLabel}</span>. Extend it
				to keep syncing.
			</p>

			{extendError && (
				<div className="mt-3 rounded-lg border border-danger-border bg-danger-surface px-3 py-2">
					<p className="m-0 text-label text-danger-deep">{extendError}</p>
				</div>
			)}

			<div className="mt-5 flex justify-end gap-3">
				<button
					type="button"
					className="rounded-lg border border-[#e5e7eb] bg-white px-4 py-2 text-body-sm font-medium text-[#374151] transition hover:bg-[#f9fafb]"
					onClick={handleDismiss}
				>
					Dismiss
				</button>
				<button
					type="button"
					disabled={isExtending}
					className="rounded-lg border border-[#111827] bg-[#111827] px-4 py-2 text-body-sm font-medium text-white transition hover:bg-black disabled:opacity-50"
					onClick={() => void handleExtend()}
				>
					{isExtending ? 'Extending...' : 'Extend session'}
				</button>
			</div>
		</AccessibleDialog>
	)
}

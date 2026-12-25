import { useState } from 'react'
import { saveJsonFile, writeClipboard } from '@/api/tauri-bridge'
import { CopyClipboardIcon, DownloadIcon, ImportJsonIcon } from '@/assets/icons'
import { ImportBundleModal } from './import-bundle-modal'
import { asmAdmin } from '@/api/asm-admin'
import { useAsm } from '@/hooks/use-asm'

export function ProposalBundleActions({ bundleId }: { bundleId?: string }) {
	const { authority, refresh } = useAsm()
	const [error, setError] = useState<string | null>(null)
	const [bundleCopied, setBundleCopied] = useState(false)
	const [bundleDownloaded, setBundleDownloaded] = useState(false)
	const [showImportModal, setShowImportModal] = useState(false)
	async function handleExport(copy: boolean) {
		if (!bundleId) return
		setError(null)
		try {
			const result = await asmAdmin('asm_admin_export_bundle', { authority, bundleId })
			if (!result.ok) throw new Error(result.error)
			if (copy) await writeClipboard(result.data)
			else await saveJsonFile(result.data, 'proposal-' + bundleId + '.json')
			const show = copy ? setBundleCopied : setBundleDownloaded
			show(true)
			setTimeout(() => show(false), 2000)
		} catch (error) {
			setError(String(error))
		} finally {
			void refresh()
		}
	}

	return (
		<>
			<div className="flex shrink-0 items-center gap-1.5">
				<div className="group relative">
					<button
						type="button"
						aria-label="Import bundle"
						onClick={() => setShowImportModal(true)}
						className={
							bundleId
								? 'inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]'
								: 'inline-flex items-center justify-center rounded-lg border border-[#e5e7eb] bg-white p-2 text-[#6b7280] transition hover:border-[#d1d5db] hover:bg-[#f9fafb] active:scale-[0.97] disabled:opacity-50'
						}
					>
						<ImportJsonIcon width={bundleId ? 12 : 16} height={bundleId ? 12 : 16} className="text-current" />
					</button>
					<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
						Import bundle
					</span>
				</div>
				{bundleId && (
					<>
						<div className="group relative">
							<button
								type="button"
								aria-label="Copy bundle"
								onClick={() => void handleExport(true)}
								className="inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]"
							>
								{bundleCopied ? (
									<span className="text-[#0f9d7a]">Copied!</span>
								) : (
									<CopyClipboardIcon width={12} height={12} className="text-current" />
								)}
							</button>
							{!bundleCopied && (
								<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
									Copy bundle
								</span>
							)}
						</div>
						<div className="group relative">
							<button
								type="button"
								aria-label="Export bundle"
								onClick={() => void handleExport(false)}
								className="inline-flex items-center gap-1 rounded-md border border-[#e5e7eb] bg-white px-2.5 py-1.5 text-label font-medium text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827]"
							>
								{bundleDownloaded ? (
									<span className="text-[#0f9d7a]">Saved!</span>
								) : (
									<DownloadIcon width={12} height={12} className="text-current" />
								)}
							</button>
							{!bundleDownloaded && (
								<span className="pointer-events-none absolute bottom-full left-1/2 mb-1.5 -translate-x-1/2 whitespace-nowrap rounded-md bg-[#111827] px-2 py-1 text-mono-sm text-white opacity-0 transition-opacity group-hover:opacity-100">
									Export bundle
								</span>
							)}
						</div>
					</>
				)}
			</div>
			{error && (
				<p role="alert" className="text-danger-deep">
					{error}
				</p>
			)}
			{showImportModal && <ImportBundleModal bundleId={bundleId} onClose={() => setShowImportModal(false)} />}
		</>
	)
}

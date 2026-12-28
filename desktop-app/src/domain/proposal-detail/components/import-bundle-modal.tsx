import { useRef, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { useJsonFileDrop } from '@/hooks/use-json-file-drop'
import { useAsm } from '@/hooks/use-asm'
import { asmAdmin } from '@/api/asm-admin'
import type { AsmLeftOut } from '@/types/asm-admin'

const secondaryButton =
	'rounded-lg border border-[#e5e7eb] bg-white px-4 py-2 text-body-sm font-medium text-[#374151] transition hover:bg-[#f9fafb] disabled:cursor-not-allowed disabled:opacity-50'
const primaryButton =
	'inline-flex items-center rounded-lg border border-[#0a0a0a] bg-[#0a0a0a] px-4 py-2 text-body-sm font-medium text-white transition hover:bg-[#2a2a2a] active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-50'

export function ImportBundleModal({ bundleId, onClose }: { bundleId?: string; onClose: () => void }) {
	const { authority, refresh } = useAsm()
	const navigate = useNavigate()
	const fileInput = useRef<HTMLInputElement>(null)
	const [raw, setRaw] = useState('')
	const [busy, setBusy] = useState(false)
	const [error, setError] = useState<string | null>(null)
	const [imported, setImported] = useState<{ bundleId: string; leftOut: AsmLeftOut[] } | null>(null)
	const drop = useJsonFileDrop({ isEnabled: !busy && !imported, onFile: handleImport })

	async function handleImport(source: File | string) {
		setBusy(true)
		setError(null)

		try {
			const text = typeof source === 'string' ? source : await source.text()
			const result = await asmAdmin('asm_admin_import_bundle', { authority, text })
			if (!result.ok) throw new Error(result.error)
			setImported(result.data)
		} catch (error) {
			setError(String(error))
		} finally {
			setBusy(false)
			void refresh()
		}
	}

	function close() {
		if (!busy) onClose()
	}

	return (
		<Backdrop onClose={close}>
			<div className="flex flex-col gap-5">
				<div>
					<h2 className="m-0 font-display text-display-sm font-normal text-[#0a0a0a]">Import bundle</h2>
					{!imported && (
						<p className="m-0 mt-1 text-body-sm text-[#6b7280]">
							Paste a complete proposal bundle or drop a JSON file here.
						</p>
					)}
				</div>
				{imported ? (
					<div className="max-h-80 space-y-2 overflow-auto break-all rounded-xl border border-[#a7f3d0] bg-[#ecfdf5] px-4 py-3">
						<p className="m-0 text-label font-semibold text-[#065f46]">
							{bundleId && imported.bundleId !== bundleId ? 'Imported a different bundle.' : 'Bundle imported.'}
						</p>
						{imported.leftOut.map((entry, i) => (
							<p key={i} className="m-0 text-label text-danger-deep">
								Left out {entry.signerPubkey} — {entry.reason}
							</p>
						))}
					</div>
				) : (
					<>
						<textarea
							className="h-40 w-full resize-none rounded-xl border border-[#e5e7eb] bg-bg-base px-4 py-3 font-mono text-label text-[#0a0a0a] outline-none transition focus:border-[#0a0a0a] focus:bg-white"
							placeholder="Paste a JSON proposal bundle here…"
							value={raw}
							onChange={(event) => setRaw(event.target.value)}
							spellCheck={false}
						/>
						{(error || drop.error) && (
							<div role="alert" className="rounded-xl border border-danger-border bg-danger-surface px-4 py-3">
								<p className="m-0 break-words text-label font-medium text-danger">{error || drop.error}</p>
							</div>
						)}
					</>
				)}
				<div className="flex items-center justify-between gap-2.5">
					<div className="flex-1">
						{!imported && (
							<>
								<input
									ref={fileInput}
									hidden
									type="file"
									accept=".json"
									disabled={busy}
									onChange={(event) => {
										const file = event.target.files?.[0]

										if (file) void handleImport(file)

										event.target.value = ''
									}}
								/>
								<button
									type="button"
									className={secondaryButton}
									disabled={busy}
									onClick={() => fileInput.current?.click()}
								>
									Choose file
								</button>
							</>
						)}
					</div>
					<div className="flex items-center gap-2.5">
						<button type="button" className={secondaryButton} disabled={busy} onClick={close}>
							{imported ? 'Close' : 'Cancel'}
						</button>
						{!imported ? (
							<button
								type="button"
								className={primaryButton}
								disabled={busy || !raw.trim()}
								onClick={() => void handleImport(raw)}
							>
								Import bundle
							</button>
						) : (
							imported.bundleId !== bundleId && (
								<button
									type="button"
									className={primaryButton}
									onClick={() => {
										onClose()
										navigate('/proposals/' + imported.bundleId)
									}}
								>
									View proposal
								</button>
							)
						)}
					</div>
				</div>
			</div>
		</Backdrop>
	)
}

function Backdrop({ children, onClose }: { children: React.ReactNode; onClose: () => void }) {
	return (
		<div
			className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 px-4"
			onClick={(e) => {
				if (e.target === e.currentTarget) onClose()
			}}
		>
			<div className="w-full max-w-120 rounded-2xl border border-[#e5e7eb] bg-white p-6 shadow-xl">{children}</div>
		</div>
	)
}

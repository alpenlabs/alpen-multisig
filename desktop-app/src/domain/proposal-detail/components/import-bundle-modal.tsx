import { useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { useJsonFileDrop } from '@/hooks/use-json-file-drop'
import { useAsm } from '@/hooks/use-asm'
import { asmAdmin } from '@/api/asm-admin'
import type { AsmLeftOut } from '@/types/asm-admin'

export function ImportBundleModal({ bundleId, onClose }: { bundleId?: string; onClose: () => void }) {
	const { authority, refresh } = useAsm()
	const navigate = useNavigate()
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
			<div className="flex flex-col gap-4">
				<h2 className="m-0 font-display text-display-sm text-[#0a0a0a]">Import bundle</h2>
				{imported ? (
					<div className="max-h-80 overflow-auto break-all text-body">
						{bundleId && imported.bundleId !== bundleId ? 'Imported a different bundle.' : 'Bundle imported.'}
						{imported.leftOut.map((entry, i) => (
							<p key={i} className="text-danger-deep">
								Left out {entry.signerPubkey} — {entry.reason}
							</p>
						))}
					</div>
				) : (
					<>
						<p className="m-0 text-body-sm text-[#6b7280]">
							Paste a complete proposal bundle or drop a JSON file here.
						</p>
						<input
							type="file"
							accept=".json"
							disabled={busy}
							onChange={(event) => {
								const file = event.target.files?.[0]
								if (file) void handleImport(file)
								event.target.value = ''
							}}
						/>
						<textarea
							className="h-48 rounded-lg border border-[#e5e7eb] p-3 font-mono text-label"
							placeholder="Paste a JSON proposal bundle here…"
							value={raw}
							onChange={(event) => setRaw(event.target.value)}
							spellCheck={false}
						/>
						{(error || drop.error) && (
							<p role="alert" className="break-all text-danger-deep">
								{error || drop.error}
							</p>
						)}
					</>
				)}
				<div className="flex justify-end gap-3">
					<button
						type="button"
						disabled={busy}
						onClick={close}
						className="rounded-lg border border-[#e5e7eb] px-4 py-2 text-body-sm"
					>
						{imported ? 'Close' : 'Cancel'}
					</button>
					{!imported ? (
						<button
							type="button"
							disabled={busy || !raw.trim()}
							onClick={() => void handleImport(raw)}
							className="rounded-lg bg-[#111827] px-4 py-2 text-body-sm text-white disabled:opacity-50"
						>
							Import bundle
						</button>
					) : (
						imported.bundleId !== bundleId && (
							<button
								type="button"
								className="rounded-lg bg-[#111827] px-4 py-2 text-body-sm text-white"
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

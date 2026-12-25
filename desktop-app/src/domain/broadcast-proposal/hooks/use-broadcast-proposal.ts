import { useEffect, useState } from 'react'
import { getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { useSession } from '@/hooks/use-session'
import { asmAdmin } from '@/api/asm-admin'
import { useAsm } from '@/hooks/use-asm'
import type { AsmBundle, AsmOwnSend, AsmSendPreview } from '@/types/asm-admin'
import { broadcastFailure } from '../model/broadcast-proposal'

export function useBroadcastProposal(
	proposal: AsmBundle | null,
	feeRateSatPerKvb: number | null,
	balance: number | undefined,
) {
	const { authority, refresh } = useAsm()
	const { offline } = useSession()
	const [preview, setPreview] = useState<AsmSendPreview | null>(null)
	const [sending, setSending] = useState(false)
	const [result, setResult] = useState<AsmOwnSend | null>(null)
	const [error, setError] = useState<string | null>(null)
	const [prepareError, setPrepareError] = useState<string | null>(null)
	const failure = error ? broadcastFailure(error) : null
	const bundleId = proposal?.bundleId
	const finished = !!result || !!failure

	useEffect(() => {
		if (!bundleId || feeRateSatPerKvb === null || sending || finished) return
		let live = true
		setPrepareError(null)
		void asmAdmin('asm_admin_prepare_send', { authority, bundleId, feeRateSatPerKvb }).then((response) => {
			if (!live) return
			if (response.ok) setPreview(response.data)
			else {
				setPreview(null)
				setPrepareError(response.error)
			}
		})
		return () => {
			live = false
		}
	}, [authority, bundleId, feeRateSatPerKvb, sending, finished, balance])

	async function broadcast() {
		if (
			!preview ||
			preview.bundleId !== bundleId ||
			preview.feeRateSatPerKvb !== feeRateSatPerKvb ||
			sending ||
			finished ||
			proposal?.status !== 'approved'
		)
			return
		setSending(true)
		setError(null)
		const response = await asmAdmin('asm_admin_send', {
			authority,
			preview,
			baseUrl: offline ? null : getOrchestratorBaseUrl(),
		})
		setPreview(null)
		if (!response.ok) setError(response.error)
		else {
			const send = response.data
			const messages = new Set<string>()
			if (send.saveBundle) messages.add('The coordinator did not confirm the reveal. Save the bundle file.')
			for (const transaction of [send.commit, send.reveal, send.child]) {
				if ('reason' in transaction) messages.add(transaction.reason)
			}
			if (messages.size) setError([...messages].join(' '))
			else setResult(send)
		}
		setSending(false)
		void refresh()
	}
	return { preview, result, error: prepareError, sendError: failure?.message ?? error, failure, sending, broadcast }
}

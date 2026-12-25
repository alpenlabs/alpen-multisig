import { useEffect, useState } from 'react'
import { getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { useSession } from '@/hooks/use-session'
import { asmAdmin } from '@/api/asm-admin'
import { useAsm } from '@/hooks/use-asm'
import type { AsmBundle, AsmOwnSend, AsmRaisePreview, AsmSendPreview } from '@/types/asm-admin'
import { broadcastFailure } from '../model/broadcast-proposal'

export function useBroadcastProposal(
	proposal: AsmBundle | null,
	revealTxid: string | null,
	feeRateSatPerKvb: number | null,
	balance: number | undefined,
) {
	const { authority, refresh } = useAsm()
	const { offline } = useSession()
	const [preview, setPreview] = useState<AsmSendPreview | AsmRaisePreview | null>(null)
	const [sending, setSending] = useState(false)
	const [result, setResult] = useState<AsmOwnSend | null>(null)
	const [error, setError] = useState<string | null>(null)
	const [prepareError, setPrepareError] = useState<string | null>(null)
	const failure = error ? broadcastFailure(error) : null
	const bundleId = proposal?.bundleId
	const finished = !!result || !!failure
	const allowed =
		revealTxid === null
			? proposal?.canSend
			: proposal?.ownSends.some((send) => send.revealTxid === revealTxid && send.canRaise)

	useEffect(() => {
		if (!allowed || !bundleId || feeRateSatPerKvb === null || sending || finished) return

		let live = true
		setPrepareError(null)
		const input = { authority, bundleId, feeRateSatPerKvb }
		const request =
			revealTxid === null
				? asmAdmin('asm_admin_prepare_send', input)
				: asmAdmin('asm_admin_prepare_raise_fee', { ...input, revealTxid })

		void request.then((response) => {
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
	}, [authority, bundleId, revealTxid, allowed, feeRateSatPerKvb, sending, finished, balance])

	async function broadcast() {
		if (
			!allowed ||
			!preview ||
			preview.bundleId !== bundleId ||
			('revealTxid' in preview ? preview.revealTxid : null) !== revealTxid ||
			preview.feeRateSatPerKvb !== feeRateSatPerKvb ||
			sending ||
			finished
		)
			return

		setSending(true)
		setError(null)
		const response =
			'revealTxid' in preview
				? await asmAdmin('asm_admin_raise_fee', { authority, preview })
				: await asmAdmin('asm_admin_send', {
						authority,
						preview,
						baseUrl: offline ? null : getOrchestratorBaseUrl(),
					})

		setPreview(null)

		if (response.ok) setResult(response.data)
		else setError(response.error)

		setSending(false)
		void refresh()
	}

	return {
		allowed,
		preview,
		result,
		error: prepareError,
		sendError: failure?.message ?? error,
		failure,
		sending,
		broadcast,
	}
}

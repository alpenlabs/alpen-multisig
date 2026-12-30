import { useCallback, useEffect, useRef, useState, useMemo } from 'react'
import { SessionExpiryModal } from '@/components/session-expiry-modal'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'
import { Navigate, Outlet, useLocation } from 'react-router-dom'
import { asmAdmin } from '@/api/asm-admin'
import { authorityFromRole, getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { AsmContext, linkBundles } from '@/hooks/use-asm'
import { useSession } from '@/hooks/use-session'
import type { AsmAuthority, AsmOverview, AsmSync } from '@/types/asm-admin'

export function AsmRole() {
	const { wallet, selectedRole, openRole, offline } = useSession()
	const authority = authorityFromRole(selectedRole)
	if (!wallet?.publicKeyHex || openRole !== selectedRole || authority === 'payout_admin')
		return <Navigate to="/" replace />
	return (
		<RoleView
			key={authority}
			authority={authority}
			signerPubkey={wallet.publicKeyHex}
			baseUrl={offline ? null : getOrchestratorBaseUrl()}
		/>
	)
}

function RoleView({
	authority,
	signerPubkey,
	baseUrl,
}: {
	authority: AsmAuthority
	signerPubkey: string
	baseUrl: string | null
}) {
	const { extendOrchestratorSession, wallet, markSignedOut } = useSession()
	const { display } = useSessionAdminId(wallet)
	const [overview, setOverview] = useState<AsmOverview | null>(null)
	const [sync, setSync] = useState<AsmSync | null>(null)
	const [error, setError] = useState<string | null>(null)
	const [signInError, setSignInError] = useState<string | null>(null)
	const [signingIn, setSigningIn] = useState(false)
	const { pathname } = useLocation()
	const pending = useRef<Promise<AsmOverview | null> | null>(null)

	// Queue actions behind any in-flight read. Timer ticks can wait for the next interval.
	const readLocal = useCallback(() => {
		const read = async () => {
			const result = await asmAdmin('asm_admin_overview', { authority })
			if (!result.ok) {
				setError(result.error)
				return null
			}
			setError(null)

			setOverview(result.data)
			return result.data
		}
		const next = pending.current ? pending.current.then(read) : read()
		pending.current = next
		void next.finally(() => {
			if (pending.current === next) pending.current = null
		})
		return next
	}, [authority])

	// Changes during a pass need at most one more pass. Timer ticks never queue one.
	const pass = useRef<'idle' | 'running' | 'requested'>('idle')
	const active = useRef(false)

	useEffect(() => {
		active.current = true

		return () => {
			active.current = false
		}
	}, [])

	const refresh = useCallback(() => {
		const local = readLocal()
		if (baseUrl === null || !active.current) return local

		const synchronize = () => {
			pass.current = 'running'
			void asmAdmin('asm_admin_sync', { authority, baseUrl }).then((result) => {
				if (!active.current) return

				if (result.ok && result.data.syncError?.code === 'signed_out') markSignedOut()

				setSync(result.ok ? result.data : { syncError: { code: 'failed', message: result.error }, refused: [] })
				void readLocal()

				if (pass.current === 'requested') synchronize()
				else pass.current = 'idle'
			})
		}

		if (pass.current === 'idle') synchronize()
		else pass.current = 'requested'

		return local
	}, [authority, baseUrl, markSignedOut, readLocal])

	useEffect(() => {
		if (!pending.current) void refresh()
	}, [refresh, pathname])

	// Nothing waits for this pass. The next read of the list starts a new one.
	useEffect(() => {
		if (!overview) return

		void asmAdmin('asm_admin_look_up_outcomes', { authority }).then((result) => {
			if (active.current && result.ok && result.data) void readLocal()
		})
	}, [authority, overview, readLocal])

	useEffect(() => {
		const timer = setInterval(() => {
			if (pending.current) return

			if (pass.current === 'idle') void refresh()
			else void readLocal()
		}, 15000)
		return () => clearInterval(timer)
	}, [readLocal, refresh])

	async function handleSignIn() {
		setSigningIn(true)
		setSignInError(null)
		try {
			await extendOrchestratorSession()
		} catch (error) {
			setSignInError(String(error))
		} finally {
			setSigningIn(false)
			void refresh()
		}
	}

	const proposals = useMemo(() => linkBundles(overview?.bundles ?? []), [overview])
	const signedOut = sync?.syncError?.code === 'signed_out'
	const currentSigner = display && overview?.signers.includes(display) ? signerPubkey : null
	const messages = [
		overview && display && !currentSigner && 'The connected wallet is no longer a signer for this role.',
		error,
		sync?.syncError?.message,
		signedOut && signInError,
		...(sync?.refused.map((item) => [item.direction, item.bundleId, item.reason].filter(Boolean).join(' · ')) ?? []),
	].filter(Boolean)
	const alert = 0 < messages.length && (
		<div
			role="alert"
			className="mx-auto mt-3 w-full max-w-200 rounded-xl break-words border border-danger-border bg-danger-surface px-4 py-3 text-body text-danger-deep"
		>
			{[...new Set(messages)].map((message, i) => (
				<p key={i} className="m-0">
					{message}
				</p>
			))}
			{signedOut && (
				<button className="mr-3 underline" disabled={signingIn} onClick={handleSignIn}>
					{signingIn ? 'Signing in…' : 'Sign in'}
				</button>
			)}
			{error && (
				<button
					className="mt-2 rounded-md border border-danger-deep bg-white px-3 py-1 text-label font-medium text-danger-deep transition hover:bg-danger-surface"
					onClick={() => void refresh()}
				>
					Retry
				</button>
			)}
		</div>
	)
	const notice =
		baseUrl !== null && sync === null ? (
			<>
				<p role="status" className="mx-auto mt-3 w-full max-w-200 text-body text-emphasis-soft">
					First sync still running. Proposals from other admins may be missing.
				</p>
				{alert}
			</>
		) : (
			alert
		)

	return (
		<AsmContext.Provider value={{ authority, signerPubkey: currentSigner, overview, proposals, refresh, notice }}>
			<SessionExpiryModal />
			<Outlet key={pathname} />
		</AsmContext.Provider>
	)
}

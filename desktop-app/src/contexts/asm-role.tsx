import { useCallback, useEffect, useRef, useState, useMemo } from 'react'
import { SessionExpiryModal } from '@/components/session-expiry-modal'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'
import { Navigate, Outlet, useLocation } from 'react-router-dom'
import { asmAdmin } from '@/api/asm-admin'
import { authorityFromRole, getOrchestratorBaseUrl } from '@/api/orchestrator-auth'
import { AsmContext, linkBundles } from '@/hooks/use-asm'
import { useSession } from '@/hooks/use-session'
import type { AsmAuthority, AsmOverview } from '@/types/asm-admin'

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
	const [error, setError] = useState<string | null>(null)
	const [signInError, setSignInError] = useState<string | null>(null)
	const [signingIn, setSigningIn] = useState(false)
	const { pathname } = useLocation()
	const pending = useRef<Promise<AsmOverview | null> | null>(null)

	// Queue actions behind any in-flight read. Timer ticks can wait for the next interval.
	const refresh = useCallback(() => {
		const read = async () => {
			const result = await asmAdmin('asm_admin_overview', { authority, baseUrl })
			if (!result.ok) {
				setError(result.error)
				return null
			}
			setError(null)
			if (result.data.syncError?.code === 'signed_out') markSignedOut()

			setOverview(result.data)
			return result.data
		}
		const next = pending.current ? pending.current.then(read) : read()
		pending.current = next
		void next.finally(() => {
			if (pending.current === next) pending.current = null
		})
		return next
	}, [authority, baseUrl, markSignedOut])

	useEffect(() => {
		if (!pending.current) void refresh()
	}, [refresh, pathname])

	useEffect(() => {
		const timer = setInterval(() => {
			if (!pending.current) void refresh()
		}, 15000)
		return () => clearInterval(timer)
	}, [refresh])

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
	const signedOut = overview?.syncError?.code === 'signed_out'
	const currentSigner = display && overview?.signers.includes(display) ? signerPubkey : null
	const messages = [
		overview && display && !currentSigner && 'The connected wallet is no longer a signer for this role.',
		error,
		overview?.syncError?.message,
		signedOut && signInError,
		...(overview?.refused.map((item) => [item.direction, item.bundleId, item.reason].filter(Boolean).join(' · ')) ??
			[]),
	].filter(Boolean)
	const notice = 0 < messages.length && (
		<div
			role="alert"
			className="mx-auto mt-3 w-full max-w-200 rounded-xl break-words border border-danger-border bg-danger-surface px-4 py-3 text-body text-danger-deep"
		>
			{messages.map((message, i) => (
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
	return (
		<AsmContext.Provider value={{ authority, signerPubkey: currentSigner, overview, proposals, refresh, notice }}>
			<SessionExpiryModal />
			<Outlet key={pathname} />
		</AsmContext.Provider>
	)
}

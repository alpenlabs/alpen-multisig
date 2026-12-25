import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import {
	authorityFromRole,
	orchestratorAuthComplete,
	orchestratorAuthGetSession,
	orchestratorAuthLogout,
	orchestratorAuthStart,
	getOrchestratorBaseUrl,
} from '@/api/orchestrator-auth'
import { walletSessionInit, walletSessionInitWatchOnly } from '@/api/admin-wallet'
import { payoutSignOut } from '@/api/payout-admin'
import { SessionContext, type SigningStepInfo } from '@/contexts/session-context'
import { initAdminWalletForAdapter } from '@/contexts/session-provider-vendor-branch'
import { AuthRole } from '@/types/auth-role'
import { tauriCall } from '@/api/tauri-bridge'
import { assertWalletPubkeyBinding } from '@/domain/sign-proposal/wallet-binding'
import { useWalletSession } from '@/hooks/use-wallet-session'
import { formatSessionCountdown } from '@/lib/format-session-countdown'

/** The session chip turns to its warning palette when less than this is left. */
const SESSION_WARNING_MS = 5 * 60_000

export function SessionProvider({ children }: { children: ReactNode }) {
	const [selectedRole, setSelectedRole] = useState(AuthRole.StrataAdministrator)
	const [openRole, setOpenRole] = useState<AuthRole | null>(null)
	const [offline, setOffline] = useState(false)
	const { wallet, setConnectedWallet, clearSession, adapter, selectAdapter } = useWalletSession()

	const [signingStep, setSigningStep] = useState<SigningStepInfo | null>(null)

	const [orchestratorExpiresAtMs, setOrchestratorExpiresAtMs] = useState<number | null>(null)

	/** Wall clock for session countdown; updated every second. */
	const [nowMs, setNowMs] = useState(() => Date.now())
	useEffect(() => {
		const id = setInterval(() => setNowMs(Date.now()), 1_000)
		return () => clearInterval(id)
	}, [])
	useEffect(() => {
		setNowMs(Date.now())
	}, [orchestratorExpiresAtMs])

	const markSignedOut = useCallback(() => setOrchestratorExpiresAtMs(null), [])
	const activeExpiresAtMs = orchestratorExpiresAtMs
	const remainingMs = Math.max(0, (activeExpiresAtMs ?? 0) - nowMs)
	const sessionTimeLabel = offline
		? 'Offline'
		: openRole && !remainingMs
			? 'Signed out'
			: formatSessionCountdown(activeExpiresAtMs ? remainingMs : null)
	const sessionWarning = 0 < remainingMs && remainingMs < SESSION_WARNING_MS

	const signOrchestratorChallenge = useCallback(async () => {
		const challengeResult = await orchestratorAuthStart({
			baseUrl: getOrchestratorBaseUrl(),
			authority: authorityFromRole(selectedRole),
		})
		if (!challengeResult.ok) {
			throw new Error(challengeResult.error)
		}

		setSigningStep({
			challengeMessage: challengeResult.data.challengeMessage,
			step: 1,
			totalSteps: 1,
		})

		const signature = await adapter.signSighash(challengeResult.data.challengeMessage)
		assertWalletPubkeyBinding(wallet?.publicKeyHex ?? '', signature.publicKeyHex)
		const completeResult = await orchestratorAuthComplete({
			baseUrl: getOrchestratorBaseUrl(),
			challengeId: challengeResult.data.challengeId,
			signerPubkey: signature.publicKeyHex,
			signatureHex: signature.signatureHex,
			signatureFormat: signature.signatureFormat,
		})
		if (!completeResult.ok) {
			throw new Error(completeResult.error)
		}

		const current = await orchestratorAuthGetSession()
		if (!current.ok) throw new Error(current.error)
		if (current.data?.authority !== authorityFromRole(selectedRole)) throw new Error('Sign in again for this role.')
		setOrchestratorExpiresAtMs(current.data.expiresAtUnixMs)
	}, [adapter, selectedRole, wallet])

	const extendOrchestratorSession = useCallback(async () => {
		try {
			await orchestratorAuthLogout()
			await signOrchestratorChallenge()
		} finally {
			setSigningStep(null)
		}
	}, [signOrchestratorChallenge])

	const connectOrchestratorSession = useCallback(
		async (workOffline = false) => {
			try {
				if (!wallet?.publicKeyHex) throw new Error('Connect a signer first.')
				const initialized = await initAdminWalletForAdapter(adapter, walletSessionInitWatchOnly, walletSessionInit)
				if (!initialized.ok) throw new Error(initialized.error)
				if (workOffline) setOrchestratorExpiresAtMs(null)
				else await signOrchestratorChallenge()
				setOffline(workOffline)
				setOpenRole(selectedRole)
			} finally {
				setSigningStep(null)
			}
		},
		[adapter, selectedRole, signOrchestratorChallenge, wallet],
	)

	const disconnectSession = useCallback(async () => {
		setOpenRole(null)
		setOffline(false)
		setOrchestratorExpiresAtMs(null)
		void (await orchestratorAuthLogout())
		void (await payoutSignOut())
		// Also clears the native Admin Wallet.
		await tauriCall('auth_logout')
		clearSession()
	}, [clearSession])

	const value = useMemo(
		() => ({
			openRole,
			offline,
			markSignedOut,
			remainingMs,
			sessionTimeLabel,
			sessionWarning,
			connectOrchestratorSession,
			disconnectSession,
			extendOrchestratorSession,
			selectedRole,
			setSelectedRole,
			wallet,
			setConnectedWallet,
			adapter,
			selectAdapter,
			clearSession,
			signingStep,
		}),
		[
			openRole,
			offline,
			markSignedOut,
			remainingMs,
			sessionTimeLabel,
			sessionWarning,
			connectOrchestratorSession,
			disconnectSession,
			extendOrchestratorSession,
			selectedRole,
			setSelectedRole,
			wallet,
			setConnectedWallet,
			adapter,
			selectAdapter,
			clearSession,
			signingStep,
		],
	)

	return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>
}

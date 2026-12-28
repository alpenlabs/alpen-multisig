import { createContext } from 'react'
import type { AuthRole } from '@/types/auth-role'
import type { WalletAccountInfo, WalletAdapter, WalletAdapterOptions, WalletVendor } from '@/wallet/types'

export type SigningStepInfo = {
	challengeMessage: string
	step: number
	totalSteps: number
}

export type SessionContextValue = {
	openRole: AuthRole | null
	offline: boolean
	markSignedOut: () => void
	remainingMs: number
	sessionTimeLabel: string
	sessionWarning: boolean
	connectOrchestratorSession: (workOffline?: boolean) => Promise<void>

	disconnectSession: () => Promise<void>

	extendOrchestratorSession: () => Promise<void>

	selectedRole: AuthRole
	setSelectedRole: (role: AuthRole) => void
	wallet: WalletAccountInfo | null
	setConnectedWallet: (info: WalletAccountInfo | null) => void
	adapter: WalletAdapter
	selectAdapter: (vendor: WalletVendor, options?: WalletAdapterOptions) => void
	clearSession: () => void
	signingStep: SigningStepInfo | null
}

export const SessionContext = createContext<SessionContextValue | null>(null)

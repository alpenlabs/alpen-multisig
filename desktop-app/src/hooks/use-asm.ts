import { createContext, useContext } from 'react'
import type { AsmAuthority, AsmBundle, AsmOverview } from '@/types/asm-admin'

export type Proposal = AsmBundle & { cancelProposal: AsmBundle | null; targetProposal: AsmBundle | null }

export function linkBundles(bundles: AsmBundle[]): Proposal[] {
	const byId = new Map(bundles.map((bundle) => [bundle.bundleId, bundle]))
	const targets = new Map(
		bundles
			.filter((bundle) => bundle.updateIdInQueue !== null)
			.map((bundle) => [bundle.updateIdInQueue + ':' + bundle.actionHex, bundle]),
	)

	return bundles.map((bundle) => ({
		...bundle,
		cancelProposal: bundle.cancelBundleId ? (byId.get(bundle.cancelBundleId) ?? null) : null,
		targetProposal: bundle.target
			? (targets.get(bundle.target.updateId + ':' + bundle.target.actionHex) ?? null)
			: null,
	}))
}

type RoleView = {
	authority: AsmAuthority
	signerPubkey: string | null
	proposals: Proposal[]
	overview: AsmOverview | null
	notice?: React.ReactNode
	refresh: () => Promise<AsmOverview | null>
}

export const AsmContext = createContext<RoleView | null>(null)

export function useAsm() {
	const view = useContext(AsmContext)
	if (!view) throw new Error('Open an ASM role first.')
	return view
}

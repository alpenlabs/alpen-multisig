import { useAsm } from '@/hooks/use-asm'
import { DisconnectButton } from '@/components/disconnect-button'
import { Navigate, useNavigate } from 'react-router-dom'
import { ShieldAccentIcon } from '@/assets/icons'
import { SafeHarborNote } from '@/components/safe-harbor-note'
import { ProposalsDashboard } from '@/domain/proposals-dashboard/components/proposals-dashboard'
import { useSafeHarborActivated } from '@/hooks/use-safe-harbor-status'
import { useSession } from '@/hooks/use-session'
import { authorityLabelForRole } from '@/lib/authority-label'
import { COUNCIL_DASHBOARD_SAFE_HARBOR_NOTE } from '@/lib/defcon-copy'
import { AuthRole } from '@/types/auth-role'
import { ScreenShell } from '@/screens/screen-shell'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function ProposalsDashboardScreen() {
	const navigate = useNavigate()
	const { wallet, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const { overview, proposals, signerPubkey, refresh, notice } = useAsm()
	const currentBlockHeight = overview?.asmHeight ?? null
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)

	const authorityLabel = authorityLabelForRole(selectedRole)

	// Read by both authorities that hold a lever answering this bridge-wide state, and by no
	// other session. The council's Defcon levers set the flag; the administrator's safe harbor
	// rotation is decided by it, since a rotation submitted after activation is accepted on chain
	// and applied nowhere. Gating it on the council alone judged every rotation against a false flag.
	const isCouncil = selectedRole === AuthRole.StrataSecurityCouncil
	const isStrataAdmin = selectedRole === AuthRole.StrataAdministrator
	const safeHarborActivated = useSafeHarborActivated(isCouncil || isStrataAdmin)

	async function handleDisconnect() {
		await disconnectSession()
	}

	const quorumReached = proposals.filter(({ status }) => status === 'approved' || status === 'awaiting_enactment')
	const pending = proposals.filter(({ status }) => status === 'pending')
	const executedOrCanceled = proposals.filter(({ status }) => status === 'enacted' || status === 'canceled')
	const expiredOrSkipped = proposals.filter(
		({ status }) => status === 'expired' || status === 'superseded' || status === 'outcome_unknown',
	)

	function path(bundleId: string) {
		const cancel = proposals.find((bundle) => bundle.bundleId === bundleId)?.target
		return '/proposals/' + bundleId + (cancel ? '/cancel' : '')
	}

	if (wallet === null) {
		return <Navigate to="/" replace />
	}

	return (
		<ScreenShell
			authorityBadge={
				<span className="inline-flex items-center gap-1.5 rounded-md border border-accent-border bg-bg-surface px-2.5 py-1.25 text-label font-medium text-accent-hover">
					<ShieldAccentIcon width={12} height={12} className="block shrink-0" />
					{authorityLabel}
				</span>
			}
			headerContent={
				<>
					<WalletSessionControl
						panel={panel}
						sessionTimeLabel={sessionTimeLabel}
						sessionWarning={sessionWarning}
						adminId={adminId}
					/>

					<DisconnectButton onClick={() => void handleDisconnect()} />
				</>
			}
		>
			<ProposalsDashboard
				authorityLabel={authorityLabel}
				errorNotice={notice}
				currentBlockHeight={currentBlockHeight}
				safeHarborActivated={safeHarborActivated}
				notice={
					isCouncil && safeHarborActivated ? (
						<SafeHarborNote>{COUNCIL_DASHBOARD_SAFE_HARBOR_NOTE}</SafeHarborNote>
					) : null
				}
				signerPubkey={signerPubkey}
				unknownUpdates={(overview?.unknownUpdates ?? []).map((update) => ({
					...update,
					cancelProposal: proposals.find((proposal) => proposal.bundleId === update.cancelBundleId) ?? null,
				}))}
				onCancelUpdate={({ updateId, actionHex }) =>
					navigate('/proposals/queued/cancel', { state: { updateId, actionHex } })
				}
				quorumReached={quorumReached}
				pending={pending}
				executedOrCanceled={executedOrCanceled}
				expiredOrSkipped={expiredOrSkipped}
				isLoading={overview === null}
				onRefresh={() => void refresh()}
				onCreateProposal={() => {
					navigate('/proposals/create')
				}}
				onViewProposal={(id) => navigate(path(id))}
				onSignProposal={(id) => navigate(path(id) + '/sign')}
				onBroadcastProposal={(id) => navigate(path(id) + '/broadcast')}
				onCancelProposal={(id) => navigate(path(id) + '/cancel')}
			/>
		</ScreenShell>
	)
}

import { useAsm } from '@/hooks/use-asm'
import { Navigate, useNavigate } from 'react-router-dom'
import { CreateProposalForm } from '@/domain/create-proposal/components/create-proposal-form'
import { useCreateProposal } from '@/domain/create-proposal/hooks/use-create-proposal'
import { useSession } from '@/hooks/use-session'
import { authorityFromRole } from '@/api/orchestrator-auth'
import { authorityLabelForRole } from '@/lib/authority-label'
import { Breadcrumbs } from '@/components/breadcrumbs'
import { DisconnectButton } from '@/components/disconnect-button'
import { ScreenShell } from '@/screens/screen-shell'
import { ShieldAccentIcon } from '@/assets/icons'
import { useWalletPanelData } from '@/domain/admin-wallet/hooks/use-wallet-panel-data'
import { WalletSessionControl } from '@/domain/admin-wallet/components/wallet-session-control'
import { useSessionAdminId } from '@/domain/admin-wallet/hooks/use-session-admin-id'

export function CreateProposalScreen() {
	const { notice, signerPubkey } = useAsm()
	const navigate = useNavigate()
	const { wallet, adapter, selectedRole, sessionTimeLabel, sessionWarning, disconnectSession } = useSession()
	const createProposal = useCreateProposal()
	const panel = useWalletPanelData()
	const adminId = useSessionAdminId(wallet)

	if (wallet === null) {
		return <Navigate to="/" replace />
	}

	const authorityLabel = authorityLabelForRole(selectedRole)
	const authority = authorityFromRole(selectedRole)

	// Payout proposals have their own transaction flow and no ASM role. A direct navigation to
	// this generic ASM form must not inherit the Strata Administrator's action menu.
	if (authority === 'payout_admin') {
		return <Navigate to="/payout-admin" replace />
	}

	async function handleDisconnect() {
		await disconnectSession()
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
			<div className="mx-auto flex w-full max-w-[760px] flex-col gap-5">
				<div>
					<Breadcrumbs />
					{notice}
				</div>
				<CreateProposalForm
					authorityLabel={authorityLabel}
					authority={authority}
					walletVendor={adapter.vendor}
					nextSeqNo={createProposal.nextSeqNo}
					sequenceError={createProposal.sequenceError}
					canSign={!!signerPubkey}
					isLoadingSeqNo={createProposal.isLoadingSeqNo}
					currentVk={createProposal.currentVk}
					isLoadingCurrentVk={createProposal.isLoadingCurrentVk}
					currentOperators={createProposal.currentOperators}
					isLoadingOperators={createProposal.isLoadingOperators}
					isSubmitting={createProposal.isSubmitting}
					error={createProposal.error}
					onClearError={createProposal.clearError}
					createdProposal={createProposal.createdProposal}
					onCancel={() => navigate('/proposals')}
					onPreviewValid={(data) => createProposal.computeProposalPreview(data)}
					onSubmitValid={(data) => createProposal.submitCreateProposal(data)}
				/>
			</div>
		</ScreenShell>
	)
}

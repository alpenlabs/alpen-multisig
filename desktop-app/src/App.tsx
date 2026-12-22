import { createBrowserRouter, Navigate, Outlet, RouterProvider } from 'react-router-dom'
import { NodeConfigProvider } from '@/contexts/node-config-provider'
import { SessionProvider } from '@/contexts/session-provider'
import { ProposalsDashboardScreen } from '@/screens/proposals-dashboard-screen'
import { WalletSessionProvider } from '@/contexts/wallet-session-provider'
import { BroadcastProposalScreen } from '@/screens/broadcast-proposal-screen'
import { CancelProposalScreen } from '@/screens/cancel-proposal-screen'
import { CancelProposalSignScreen } from '@/screens/cancel-proposal-sign-screen'
import { ProposalDetailScreen } from '@/screens/proposal-detail-screen'
import { CreateProposalScreen } from '@/screens/create-proposal-screen'
import { SignScreen } from '@/screens/sign-screen'
import { WalletConnectScreen } from '@/screens/wallet-connect-screen'
import { PayoutAdminScreen } from '@/screens/payout-admin-screen'

import { AsmRole } from '@/contexts/asm-role'

function AppLayout() {
	return (
		<NodeConfigProvider>
			<WalletSessionProvider>
				<SessionProvider>
					<Outlet />
				</SessionProvider>
			</WalletSessionProvider>
		</NodeConfigProvider>
	)
}

const router = createBrowserRouter([
	{
		element: <AppLayout />,
		children: [
			{ path: '/', element: <WalletConnectScreen /> },
			{
				element: <AsmRole />,
				children: [
					{ path: '/proposals', element: <ProposalsDashboardScreen /> },
					{ path: '/proposals/create', element: <CreateProposalScreen /> },
					{ path: '/dev/proposal', element: <CreateProposalScreen /> },
					{ path: '/proposals/:actionId', element: <ProposalDetailScreen /> },
					{ path: '/proposals/:actionId/sign', element: <SignScreen /> },
					{ path: '/dev/sign', element: <SignScreen /> },
					{ path: '/proposals/:actionId/broadcast', element: <BroadcastProposalScreen /> },
					{ path: '/proposals/:actionId/cancel', element: <CancelProposalScreen /> },
					{ path: '/proposals/:actionId/cancel/sign', element: <CancelProposalSignScreen /> },
					{ path: '/proposals/:actionId/cancel/broadcast', element: <BroadcastProposalScreen /> },
				],
			},
			{ path: '/payout-admin', element: <PayoutAdminScreen /> },
			{ path: '*', element: <Navigate to="/" replace /> },
		],
	},
])

export default function App() {
	return <RouterProvider router={router} />
}

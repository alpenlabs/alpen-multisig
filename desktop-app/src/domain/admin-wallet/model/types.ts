// Domain-level type re-exports.
// Components must import domain types from here, not from @/api/admin-wallet directly.
export type {
	AdminWalletError,
	SyncStatusDto,
	SyncProgressDto,
	KeychainDto,
	SendInput,
	SendResultDto,
	SendEstimateDto,
} from '@/api/admin-wallet'

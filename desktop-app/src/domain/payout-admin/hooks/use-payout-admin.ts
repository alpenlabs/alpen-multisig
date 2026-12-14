import { canSign, mapBundles } from '../model/payout-mapping'
import { useState, useEffect, useRef, useCallback } from 'react'
import * as api from '@/api/payout-admin'
import { saveJsonFile, writeClipboard } from '@/api/tauri-bridge'
import type { ApiResult } from '@/types'
import type { PastBlockPayoutsTx, ActiveModal } from '../model/payout-admin.types'

const EMPTY_OVERVIEW: api.PayoutOverview = {
	hidden: 0,
	bundles: [],
	past: [],
	sharedInputs: [],
	syncError: null,
	refused: [],
}

export const SIGNING_TRANSACTION = 'Signing the block payouts transaction…'

export type Tab = 'pending' | 'past'

export type PasteResult = { ok: true } | { ok: false; invalidSignatures: string[] }

export type PayoutAdminHook = ReturnType<typeof usePayoutAdmin>

export function usePayoutAdmin() {
	const [activeTab, setActiveTab] = useState<Tab>('pending')
	const [overview, setOverview] = useState<api.PayoutOverview>(EMPTY_OVERVIEW)
	const [stale, setStale] = useState(false)
	const [session, setSession] = useState<api.PayoutSession | null>(null)
	const [identity, setIdentity] = useState<api.PayoutIdentity | null>(null)
	const [deployment, setDeployment] = useState<api.PayoutDeployment | null>(null)
	// Why the payout admin files were refused; stays until a load succeeds or the admin signs out.
	const [deploymentError, setDeploymentError] = useState<string | null>(null)
	const [activeModal, setActiveModal] = useState<ActiveModal>(null)
	const [review, setReview] = useState<api.PayoutSignInReview | null>(null)
	const [toast, setToast] = useState<string | null>(null)
	const [error, setError] = useState<string | null>(null)
	// What the app is doing right now, shown next to a spinner; null when idle.
	const [working, setWorking] = useState<string | null>(null)
	const lock = useRef(false)
	const signingTransaction = working === SIGNING_TRANSACTION

	const clearSession = useCallback(() => {
		setSession(null)
		setReview(null)
		setActiveModal(null)
		setOverview(EMPTY_OVERVIEW)
		setStale(false)
	}, [])

	const handleError = useCallback(
		(message: string, report: (message: string) => void = setError) => {
			if (/^(Coordinator 401\b|Sign in again: session expired)/.test(message)) {
				clearSession()
				setError(message)
			} else report(message)
		},
		[clearSession],
	)

	const run = useCallback(
		async (action: () => Promise<void>, label = 'Working…', report?: (message: string) => void) => {
			if (lock.current) return

			lock.current = true
			setWorking(label)
			setToast(null)
			setError(null)
			try {
				await action()
			} catch (error) {
				handleError(String(error instanceof Error ? error.message : error), report)
			} finally {
				lock.current = false
				setWorking(null)
			}
		},
		[handleError],
	)

	const refresh = useCallback(async () => {
		const result = await api.payoutOverview()

		if (!result.ok) {
			setStale(true)
			throw new Error(result.error)
		}

		setOverview(result.data)
		setStale(false)
	}, [])

	useEffect(() => {
		// Keep the reviewed row in place until the Ledger returns.
		if (!session || signingTransaction) return

		let live = true
		let polling = false

		const poll = async () => {
			if (session.expiresAtUnixSeconds <= Date.now() / 1000) {
				clearSession()

				return
			}

			if (polling) return

			polling = true
			const result = await api.payoutOverview()
			polling = false

			if (live) {
				setStale(!result.ok)
				if (result.ok) setOverview(result.data)
				else handleError(result.error)
			}
		}

		void poll()
		const timer = setInterval(() => void poll(), 15_000)

		return () => {
			live = false
			clearInterval(timer)
		}
	}, [session, signingTransaction, clearSession, handleError])

	useEffect(() => {
		if (!toast) return

		const timer = setTimeout(() => setToast(null), 4000)

		return () => clearTimeout(timer)
	}, [toast])

	const closeModal = () => {
		if (!lock.current) {
			setActiveModal(null)
			setReview(null)
		}
	}

	const showPaste = (value: api.PayoutPasteResult): PasteResult =>
		value.invalid.length
			? { ok: false, invalidSignatures: value.invalid.map((invalid) => `${invalid.raw}: ${invalid.reason}`) }
			: { ok: true }

	const pendingBundles = mapBundles(overview, session?.adminKey ?? '')
	const pendingTxs = pendingBundles.flatMap((bundle) => bundle.txs)

	const pastTxs: PastBlockPayoutsTx[] = overview.past.map((tx) => ({
		id: tx.txid,
		blockTimestamp: tx.blockTimeUnixSeconds === null ? undefined : new Date(tx.blockTimeUnixSeconds * 1000),
	}))

	return {
		stale,
		hidden: overview.hidden,
		syncError: overview.syncError,
		refused: overview.refused,
		activeTab,
		setActiveTab,
		pendingBundles,
		pastTxs,
		session,
		identity,
		deployment,
		deploymentError,
		review,
		handleError,
		busy: working !== null,
		working,
		signingTransaction,
		run,
		toast,
		error,
		dismissError: () => setError(null),
		toSign: pendingTxs.filter((tx) => tx.verified && canSign(tx)).length,
		activeModal,
		hasConflicts: pendingTxs.some((tx) => tx.sharesInput),
		closeModal,
		// Signs out and forgets the loaded payout admin files. The Ledger identity stays: no setting changes it.
		reset: () => {
			void api.payoutSignOut()
			clearSession()
			setDeployment(null)
			setDeploymentError(null)
		},

		readIdentity: () =>
			run(async () => {
				setIdentity(null)
				setIdentity(await unwrap(api.payoutIdentity()))
			}, 'Reading the Ledger identity…'),

		showKey: () =>
			run(async () => {
				setIdentity(await unwrap(api.payoutShowKey()))
			}, 'Check the address on your Ledger…'),

		loadDeployment: (signers: string) =>
			run(async () => {
				setDeployment(null)
				setDeploymentError(null)
				const result = await api.payoutLoadDeployment(signers)

				if (result.ok) setDeployment(result.data)
				else setDeploymentError(result.error)
			}, 'Loading ASM history and signers.toml…'),

		// Starts the Ledger at once: the sign-in review has nothing to decide on this screen, only text to compare.
		signIn: (url: string) =>
			run(async () => {
				if (!identity) setIdentity(await unwrap(api.payoutIdentity()))

				const value = await unwrap(api.payoutSignInReview(url))
				setReview(value)
				try {
					setSession(await unwrap(api.payoutSignIn(value.reviewId)))
				} finally {
					setReview(null)
				}
			}, 'Waiting for your Ledger…'),

		// Offline: the same screens without the coordinator. Nothing is synchronized until a later sign-in.
		goOffline: () =>
			run(async () => {
				await unwrap(api.payoutSignOut())
				const current = identity ?? (await unwrap(api.payoutIdentity()))
				setIdentity(current)
				setSession({ adminKey: current.adminKey, expiresAtUnixSeconds: Number.POSITIVE_INFINITY })
			}, 'Reading the Ledger identity…'),

		signPending: async (reviewId: string) => {
			const result = showPaste(await unwrap(api.payoutSignPending(reviewId)))
			await refresh()

			if (!result.ok) throw new Error(result.invalidSignatures.join('\n'))

			setToast('Signature added.')
		},

		openVerifyModal: () => {
			setError(null)
			setActiveModal({ kind: 'verify' })
		},

		// Claims of the pasted reports that no pending bundle holds: the dialog offers the Block payouts page with them.
		handleVerifyReports: async (text: string): Promise<api.PayoutPendingReports | null> => {
			let result: api.PayoutPendingReports | null = null
			await run(
				async () => {
					const verified = await unwrap(api.payoutVerifyPendingReports(text))
					result = verified
					await refresh()
				},
				'Verifying the false-claim reports…',
				// PRD 6.b.5.b. A failed refresh after a passed check keeps its own message.
				(message) => setError(result ? message : `Failed verification\n${message}`),
			)

			return result
		},

		openPasteModal: (bundleId: string, txId: string) => {
			setError(null)
			setActiveModal({ kind: 'paste', bundleId, txId })
		},

		openCreateModal: () => {
			setError(null)
			setActiveModal({ kind: 'create' })
		},

		// "Block payouts" in the verify dialog: the Block payouts page with the leftover claims of that verification.
		openLeftovers: (text: string, reports: api.PayoutPendingReports) => {
			setError(null)
			setActiveModal({ kind: 'create', initial: { text, reports } })
		},

		// Closes the Block payouts page. Its bundle exists since the first confirmation on the Ledger.
		finishCreate: () =>
			run(async () => {
				const created = await unwrap(api.payoutFinishBlockPayouts())
				setActiveModal(null)
				setActiveTab('pending')

				if (0 < created.transactions)
					setToast(
						created.transactions === 1
							? 'A bundle with 1 block payouts transaction was created.'
							: `A bundle with ${created.transactions} block payouts transactions was created.`,
					)

				await refresh()
			}, 'Closing the page…'),

		handlePasteSignatures: async (bundleId: string, txid: string, text: string): Promise<PasteResult> => {
			let result: PasteResult = { ok: false, invalidSignatures: ['Import failed; see error message.'] }
			await run(async () => {
				result = showPaste(await unwrap(api.payoutPasteSignatures(bundleId, txid, text)))
				await refresh()
			})

			return result
		},

		importBundle: (file: File) =>
			run(async () => {
				const result = await unwrap(api.payoutImportBundle(await file.text()))
				setActiveTab('pending')
				setToast(
					result.wasKnown
						? `Bundle merged: ${result.addedSignatures} ${result.addedSignatures === 1 ? 'signature' : 'signatures'} added.`
						: 'Bundle imported.',
				)
				await refresh()
			}, 'Importing the bundle…'),

		exportBundle: (bundleId: string) =>
			run(async () => {
				await saveJsonFile(
					await unwrap(api.payoutExportBundle(bundleId)),
					`block-payouts-bundle-${bundleId.slice(0, 12)}.json`,
				)
			}),

		exportTransaction: (bundleId: string, id: string) =>
			run(async () => {
				await writeClipboard(await unwrap(api.payoutExportTransaction(bundleId, id)))
				setToast('Raw transaction copied.')
			}),

		handleCopySignatures: (bundleId: string, id: string) =>
			run(async () => {
				await writeClipboard(await unwrap(api.payoutCopySignatures(bundleId, id)))
				setToast('Signatures copied.')
			}),

		handleRebroadcast: (bundleId: string, id: string) =>
			run(async () => {
				const result = await unwrap(api.payoutRebroadcast(bundleId, id))
				await refresh()

				if (result.broadcastError) throw new Error(result.broadcastError)

				setToast('Transaction broadcast.')
			}),

		confirmTransaction: async (reviewId: string, onConfirmed: () => void) => {
			await unwrap(api.payoutConfirmTransaction(reviewId))
			onConfirmed()
			await refresh().catch((error: Error) => handleError(error.message))
		},
	}
}

export async function unwrap<T>(request: Promise<ApiResult<T>>): Promise<T> {
	const result = await request

	if (!result.ok) throw new Error(result.error)

	return result.data
}

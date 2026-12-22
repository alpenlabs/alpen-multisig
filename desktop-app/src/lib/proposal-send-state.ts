import type { BroadcastStatus, ProposalStatus } from '@/api/proposals'
import { normalizePubkey } from '@/lib/pubkey'

/**
 * What the proposal screens should offer for sending the commit+reveal bundle,
 * and what they should say about where that bundle currently is (#432).
 *
 * The dashboard and the detail screen each used to answer this themselves, and
 * they drifted: the detail screen offered "Send" on quorum alone, so it kept
 * offering it after the bundle had already been broadcast. Both read from here
 * now.
 */
export type ProposalSendState =
	/** Sending is not on the table: no quorum yet, or the proposal is terminal. */
	| { kind: 'unavailable' }
	/** Quorum reached and nothing broadcast yet — the Send button shows. */
	| { kind: 'ready' }
	/** Broadcast is under way on Bitcoin. No button; the label says which leg. */
	| { kind: 'in-flight'; label: string; detail: string }
	/** Reveal confirmed on Bitcoin, waiting for the ASM to apply the change. */
	| { kind: 'confirmed'; label: string; detail: string }
	/** Broadcast failed. The button comes back as a retry — the backend allows it. */
	| { kind: 'failed'; label: string; detail: string }
	/** This proposal's sequence number is spent. Nothing to press, ever again. */
	| { kind: 'superseded'; label: string; detail: string }

/**
 * A `commit_broadcasted` claim that never stored a txid and is past the backend's
 * reclaim window. The claim ran, the bundle did not, and the backend takes the row
 * again, so the app offers send. The backend decides `broadcastClaimStale` on its own
 * clock: inside the window the claimer may still be at the device, and the row stays
 * in flight for every other signer.
 */
export function isAbandonedCommitClaim(broadcastStatus: BroadcastStatus, broadcastClaimStale?: boolean): boolean {
	return broadcastStatus === 'commit_broadcasted' && broadcastClaimStale === true
}

type SendStateInput = {
	status: ProposalStatus
	broadcastStatus: BroadcastStatus
	/** Backend verdict on an empty `commit_broadcasted` claim — see `isAbandonedCommitClaim`. */
	broadcastClaimStale?: boolean
	/**
	 * A safe harbor rotation the bridge accepted and applied nowhere, because the harbor was
	 * already up. Decided by the caller — see `harborFrozeDestination` — since answering it needs
	 * a live chain read and this module is pure.
	 */
	harborFrozeDestination?: boolean
	broadcastError?: string | null
}

/** Copy for a `failed` row (#516): never sent, or sent and later dropped from the network. */
export function failedBroadcastDetail(broadcastError: string | null | undefined): string {
	if (broadcastError?.startsWith('dropped:')) {
		return 'The bundle dropped out of the network. You can send it again.'
	}
	return 'The bundle was not broadcast. You can send it again.'
}

/**
 * Definitions of every broadcast stage, in transition order. This table is what
 * the user-facing lifecycle doc describes, so keep the two in step.
 *
 * Each line says what the app did and what it has seen — never where a transaction is now. The
 * status here is the last one that was persisted; nothing re-reads the mempool once the send
 * screen is closed, so "it is in the mempool" was an assertion no code had checked, and it read
 * identically whether the transaction was propagating normally or had been dropped hours ago.
 */
const STAGE: Record<Exclude<BroadcastStatus, 'idle'>, { label: string; detail: string }> = {
	commit_broadcasted: {
		label: 'Commit sent',
		detail: 'The commit transaction was broadcast. The app has not seen it confirm.',
	},
	commit_confirmed: {
		label: 'Commit confirmed',
		detail: 'The commit transaction is mined. The reveal transaction goes out next.',
	},
	reveal_broadcasted: {
		label: 'Reveal sent',
		detail: 'The reveal transaction was broadcast. The app has not seen it confirm.',
	},
	reveal_confirmed: {
		label: 'Reveal confirmed — awaiting ASM enactment',
		detail:
			'Both transactions are on chain. Nothing left to send: the ASM applies the change if it accepts the action.',
	},
	failed: {
		label: 'Send failed',
		detail: 'The bundle was not broadcast. You can send it again.',
	},
}

/**
 * Said wherever the broadcast stage would be said, because it replaces it: this is the one
 * terminal state a signer is likely to have been waiting on when it arrives.
 *
 * Two ways to get here, and they are not the same thing to the person reading. A bundle whose
 * reveal was mined reached the chain and lost the race — it cost the commit and reveal fees, and
 * it is the case where the attribution rests on a sequence number rather than on a receipt, since
 * the ASM discards a refused action silently. A bundle that never confirmed never got that far.
 */
const SUPERSEDED_AFTER_CONFIRMATION = {
	label: 'Superseded',
	detail:
		'This transaction was mined, but another action had already used its sequence number, so the ASM did not apply it. The signatures are bound to that number, so it cannot be sent again — a replacement has to be created and signed. The commit and reveal fees were spent.',
}

/**
 * The third way, and the only one where a replacement is the wrong advice.
 *
 * A safe harbor rotation submitted after the harbor is activated is accepted on chain in full:
 * the signature verifies, the sequence number is consumed and the queue entry drains.
 * `SafeHarbor::update_address` then refuses the change and returns a boolean the bridge
 * subprotocol discards — no log, no error. So the sequence number is gone for the same reason as
 * above, but nothing raced this proposal, and nothing will do better: there is no de-escalation
 * upstream, so a replacement meets the same frozen destination. Constraint 1 in
 * docs/specs/security-council-safe-harbor-address.md.
 */
const SUPERSEDED_BY_FROZEN_HARBOR = {
	label: 'Superseded',
	detail:
		'The safe harbor is already active, so the bridge\u2019s destination is frozen: this transaction was mined and the ASM accepted it, and nothing changed. The signatures are bound to a sequence number that is now spent, and a replacement would be discarded the same way while the harbor is up. The commit and reveal fees were spent.',
}

const SUPERSEDED_BEFORE_CONFIRMATION = {
	label: 'Superseded',
	detail:
		'Another action used this sequence number before this proposal reached a block. The signatures are bound to that number, so it can no longer be sent — a replacement has to be created and signed.',
}

export function proposalSendState(proposal: SendStateInput): ProposalSendState {
	// Answered ahead of the terminal check below, because it is the one terminal state with
	// something of its own to say — including which of the two ways it got there. Quorum never
	// enters into it: the sequence number is gone either way.
	if (proposal.status === 'superseded') {
		// Being swallowed by the harbor requires reaching a block, so the frozen variant is a
		// refinement of the confirmed one and never of the other.
		const stage =
			proposal.broadcastStatus === 'reveal_confirmed'
				? proposal.harborFrozeDestination === true
					? SUPERSEDED_BY_FROZEN_HARBOR
					: SUPERSEDED_AFTER_CONFIRMATION
				: SUPERSEDED_BEFORE_CONFIRMATION
		return { kind: 'superseded', ...stage }
	}

	// Only an approved proposal has a bundle to broadcast. Quorum alone is not
	// enough: the backend approves the proposal before the bundle exists.
	if (proposal.status !== 'approved') return { kind: 'unavailable' }

	switch (proposal.broadcastStatus) {
		case 'idle':
			return { kind: 'ready' }
		case 'failed':
			return {
				kind: 'failed',
				label: STAGE.failed.label,
				detail: failedBroadcastDetail(proposal.broadcastError),
			}
		case 'commit_broadcasted':
			if (isAbandonedCommitClaim(proposal.broadcastStatus, proposal.broadcastClaimStale)) {
				return {
					kind: 'failed',
					label: STAGE.failed.label,
					detail: failedBroadcastDetail(proposal.broadcastError),
				}
			}
			return { kind: 'in-flight', ...STAGE.commit_broadcasted }
		case 'reveal_confirmed':
			return { kind: 'confirmed', ...STAGE.reveal_confirmed }
		default:
			return { kind: 'in-flight', ...STAGE[proposal.broadcastStatus] }
	}
}

/** Whether the Send button is rendered at all — `ready` sends, `failed` retries. */
export function showsSendButton(state: ProposalSendState): boolean {
	return state.kind === 'ready' || state.kind === 'failed'
}

/** Button caption, so both screens word the retry identically. */
export function sendButtonLabel(state: ProposalSendState): string {
	return state.kind === 'failed' ? 'Retry send' : 'Send'
}

type AdditionalPairInput = {
	status: ProposalStatus
	broadcastStatus: BroadcastStatus
	revealTxid?: string
	broadcastAttempts?: ReadonlyArray<{ broadcasterPubkey: string | null }> | null
}

/**
 * An approved proposal with a commit + reveal pair on its way: registered with its txids, not yet
 * mined, not failed. The only state another pair can be sent beside (#605).
 */
export function hasPairInFlight(proposal: Omit<AdditionalPairInput, 'broadcastAttempts'>): boolean {
	if (proposal.status !== 'approved') return false
	return (
		(proposal.broadcastStatus === 'commit_broadcasted' && proposal.revealTxid !== undefined) ||
		proposal.broadcastStatus === 'commit_confirmed' ||
		proposal.broadcastStatus === 'reveal_broadcasted'
	)
}

/**
 * Whether this signer may send their own commit + reveal pair beside the one in flight (#605).
 *
 * A low-fee bundle can sit in the mempool with nobody else able to advance it. Every pair carries
 * the same signed payload, so whichever reveal is mined first is the one the ASM acts on. Offered
 * only beside a pair that is on its way — an empty claim is a signer still at the device, and
 * `idle` / `failed` already offer Send — and only to a signer with no pair of their own on its
 * way.
 */
export function canSendAdditionalPair(proposal: AdditionalPairInput, signerPubkey: string | null): boolean {
	if (signerPubkey === null || !hasPairInFlight(proposal)) return false
	// No list at all is an orchestrator without the registration endpoint (#605).
	if (proposal.broadcastAttempts === undefined || proposal.broadcastAttempts === null) return false
	const own = normalizePubkey(signerPubkey)
	const sentBefore = proposal.broadcastAttempts.some(
		(attempt) => attempt.broadcasterPubkey !== null && normalizePubkey(attempt.broadcasterPubkey) === own,
	)
	return !sentBefore
}

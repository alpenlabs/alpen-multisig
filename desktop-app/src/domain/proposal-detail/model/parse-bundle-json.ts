import { broadcastStatusSchema } from '@/api/ipc-schemas'
import type { BroadcastStatus, Proposal, ProposalStatus } from '@/api/proposals'
import { importedTxid } from './imported-pair'
import type { PastedSignature } from './pasted-signature'

export type ProposalIdentity = Pick<Proposal, 'actionHex' | 'seqNo' | 'authority'>

export type ImportBroadcastState = {
	namesProposal: boolean
	broadcastStatus: Exclude<BroadcastStatus, 'idle' | 'failed'> | null
	commitTxid: string | null
	revealTxid: string | null
	proposalStatus: ProposalStatus | null
}

export type ParseResult =
	| {
			ok: true
			newSigs: PastedSignature[]
			skipped: number
			broadcastState: ImportBroadcastState
	  }
	| { ok: false; error: string }

const PROPOSAL_STATUSES: ProposalStatus[] = ['pending', 'approved', 'enacted', 'canceled', 'expired', 'superseded']

export function parseBundleJson(
	raw: string,
	existingSignatures: Array<{ signerPubkey: string; signatureHex: string }>,
	existingCommitTxid: string | null,
	existingRevealTxid: string | null,
	expectedProposal?: ProposalIdentity,
): ParseResult {
	let parsed: unknown
	try {
		parsed = JSON.parse(raw)
	} catch {
		return { ok: false, error: 'Invalid JSON — paste a proposal bundle or signatures array.' }
	}

	let candidates: unknown[] = []
	let namesProposal = false
	let broadcastStatus: ImportBroadcastState['broadcastStatus'] = null
	let commitTxid: string | null = null
	let revealTxid: string | null = null
	let proposalStatus: ProposalStatus | null = null

	if (Array.isArray(parsed)) {
		candidates = parsed
	} else if (typeof parsed === 'object' && parsed !== null) {
		const obj = parsed as Record<string, unknown>

		if (expectedProposal !== undefined) {
			const payloads = [obj['actionHex'], obj['action_hex']].filter((value) => value !== undefined)
			const sequenceNumbers = [obj['seqNo'], obj['seq_no']].filter((value) => value !== undefined)

			if (payloads.length === 0 || sequenceNumbers.length === 0 || obj['authority'] === undefined) {
				return { ok: false, error: 'This bundle does not name its proposal. Paste only its signatures list instead.' }
			}

			if (
				!payloads.every(
					(payload) =>
						typeof payload === 'string' && payload.toLowerCase() === expectedProposal.actionHex.toLowerCase(),
				) ||
				!sequenceNumbers.every((sequenceNumber) => sequenceNumber === expectedProposal.seqNo) ||
				obj['authority'] !== expectedProposal.authority
			) {
				return { ok: false, error: 'This bundle belongs to a different proposal.' }
			}

			namesProposal = true
		}

		if (!Array.isArray(obj['signatures'])) {
			return { ok: false, error: 'Expected a signatures array or an object with a "signatures" field.' }
		}

		candidates = obj['signatures'] as unknown[]
		const bundleStatus = broadcastStatusSchema.safeParse(obj['broadcastStatus'] ?? obj['broadcast_status'])

		if (bundleStatus.success && bundleStatus.data !== 'idle' && bundleStatus.data !== 'failed') {
			broadcastStatus = bundleStatus.data
		}

		// Keep both bundle TXIDs for verification, even if the row already has them.
		commitTxid = importedTxid(obj['commitTxid'] ?? obj['commit_txid'], existingCommitTxid, broadcastStatus !== null)
		revealTxid = importedTxid(obj['revealTxid'] ?? obj['reveal_txid'], existingRevealTxid, broadcastStatus !== null)

		// Parse proposal status
		const rawStatus = obj['status']
		if (typeof rawStatus === 'string' && (PROPOSAL_STATUSES as string[]).includes(rawStatus)) {
			proposalStatus = rawStatus as ProposalStatus
		}
	} else {
		return { ok: false, error: 'Unrecognized format — paste a proposal bundle or signatures array.' }
	}

	const validSigs: PastedSignature[] = []
	for (const item of candidates) {
		const entry = item as Record<string, unknown>
		if (
			typeof item === 'object' &&
			item !== null &&
			typeof entry['signerPubkey'] === 'string' &&
			typeof entry['signatureHex'] === 'string'
		) {
			validSigs.push({
				signerPubkey: entry['signerPubkey'] as string,
				signatureHex: entry['signatureHex'] as string,
			})
		}
	}

	if (validSigs.length === 0 && broadcastStatus === null && commitTxid === null && revealTxid === null) {
		return {
			ok: false,
			error: 'No valid signatures found and no new broadcast state detected. Nothing to sync.',
		}
	}

	const existingKeys = new Set(existingSignatures.map((s) => s.signerPubkey.toLowerCase()))
	const newSigs = validSigs.filter((s) => !existingKeys.has(s.signerPubkey.toLowerCase()))
	const skipped = validSigs.length - newSigs.length

	return {
		ok: true,
		newSigs,
		skipped,
		broadcastState: { namesProposal, broadcastStatus, commitTxid, revealTxid, proposalStatus },
	}
}

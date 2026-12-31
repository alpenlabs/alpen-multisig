import assert from 'node:assert/strict'
import {
	changedNothingActionIds,
	harborFrozeDestination,
	type HarborActivationCandidate,
} from '../safe-harbor-redundancy.ts'

function proposal(overrides: Partial<HarborActivationCandidate> = {}): HarborActivationCandidate {
	return {
		bundleId: 'a',
		actionType: 'defcon_1',
		status: 'enacted',
		unverified: false,
		activationHeight: 100,
		seqNo: '1',
		...overrides,
	}
}

// ── Height beats sequence number, across both Defcon types ─────────────────
// The discriminating case: a Defcon 3 revealed at block 100 with `defcon3 = 20` matures at 120,
// and a Defcon 1 revealed at 118 sweeps the bridge two blocks before it. The Defcon 3 holds the
// LOWER sequence number, so ordering by seqno names it the activator and leaves a genuinely
// redundant proposal unbadged. The activation height is what tells the truth.
{
	const redundant = changedNothingActionIds([
		proposal({ bundleId: 'd3', seqNo: '5', activationHeight: 120, actionType: 'defcon_3' }),
		proposal({ bundleId: 'd1', seqNo: '6', activationHeight: 118, actionType: 'defcon_1' }),
	])
	assert.ok(redundant.has('d3'), 'the Defcon 3 matured after the harbor was already up')
	assert.ok(!redundant.has('d1'), 'the Defcon 1 activated it, despite the higher sequence number')
}

// ── Monotone heights: the earliest activates ────────────────────────────────────────────────
// The earliest enacted proposal is the one that activated the safe harbor; every enacted one
// after it ran against a flag that was already true. Heights are monotone in seqno here, which is
// what a Defcon-1-only history always looks like: a Defcon 1's lock period is 0, so its activation
// height is its reveal block, and the ASM accepts at the reveal.
{
	const redundant = changedNothingActionIds([
		proposal({ bundleId: 'c', seqNo: '4', activationHeight: 140 }),
		proposal({ bundleId: 'a', seqNo: '1', activationHeight: 110 }),
		proposal({ bundleId: 'b', seqNo: '2', activationHeight: 120, status: 'superseded' }),
		proposal({ bundleId: 'd', seqNo: '3', activationHeight: 130 }),
	])
	assert.deepEqual([...redundant].sort(), ['c', 'd'], 'every enactment after the first is redundant')
	assert.ok(!redundant.has('a'), 'the earliest activation height is the one that turned the harbor on')
	assert.ok(!redundant.has('b'), 'a proposal that never enacted changed nothing to report')
}

// ── An outcome from the coordinator decides nothing here ────────────────────────────────────
assert.deepEqual(
	[
		...changedNothingActionIds([
			proposal({ bundleId: 'claimed', seqNo: '1', activationHeight: 90, unverified: true }),
			proposal({ bundleId: 'first', seqNo: '2', activationHeight: 100 }),
			proposal({ bundleId: 'second', seqNo: '3', activationHeight: 110 }),
			proposal({ bundleId: 'late claim', seqNo: '4', activationHeight: 120, unverified: true }),
		]),
	],
	['second'],
)

// ── Another action type shares no state with the safe harbor ───────────────
// Heights are non-null on purpose: with nulls this would pass for the wrong reason.
assert.equal(
	changedNothingActionIds([
		proposal({ bundleId: 'x', seqNo: '1', activationHeight: 100, actionType: 'vk_update' }),
		proposal({ bundleId: 'y', seqNo: '2', activationHeight: 105, actionType: 'vk_update' }),
	]).size,
	0,
	'only harbor-activating actions are considered',
)

// ── A null activation height is neither activator nor redundant ────────────
// The height is computed once, non-fatally, when the reveal confirms, and never retried, so a null
// is a missing observation rather than an early block.
//
// This case is also where the rule COSTS something, and the fixture is built to show it: if
// `unknown-height` is what really activated the harbor, then `first` changed nothing and ordering
// by seqno would have badged it without needing the height. Here it goes unbadged. The trade
// is that a row with no height cannot be ranked against one with a real number without guessing its
// position from the sequence number, which is sound for a Defcon 1 and false for a Defcon 3. The
// badge errs towards saying nothing rather than towards calling an activation redundant. The real
// fix is a backend that retries the height.
{
	const redundant = changedNothingActionIds([
		proposal({ bundleId: 'unknown-height', seqNo: '1', activationHeight: null }),
		proposal({ bundleId: 'first', seqNo: '2', activationHeight: 100 }),
		proposal({ bundleId: 'later', seqNo: '3', activationHeight: 105 }),
	])
	assert.deepEqual([...redundant], ['later'], 'the earliest KNOWN height is the activator')
	assert.ok(!redundant.has('unknown-height'), 'a proposal with no height makes no claim either way')
}

// ── All heights null: no activator, no badges. Deliberate ──────────────────
// Every proposal that enacted before the activation_height migration carries null forever, and it
// has no backfill. The badge disappearing is the correct failure: the dashboard still reports the
// harbor from a live chain read, it just stops attributing the activation to a row. A future
// author who "fixes" this by falling back to the sequence number should go red here.
assert.equal(
	changedNothingActionIds([
		proposal({ bundleId: 'old-1', seqNo: '1', activationHeight: null }),
		proposal({ bundleId: 'old-2', seqNo: '2', activationHeight: null }),
	]).size,
	0,
	'no evidence of which one activated the harbor means no claim about either',
)

// ── A tie is broken by sequence number, not by arrival order ───────────────
// Two proposals can share an activation height. `Array.prototype.sort` is stable, so without a
// tie-break the winner would be whichever the backend happened to return first — the higher-seqno
// one is placed first here precisely to catch that.
{
	const redundant = changedNothingActionIds([
		proposal({ bundleId: 'later-seqno', seqNo: '9', activationHeight: 200 }),
		proposal({ bundleId: 'earlier-seqno', seqNo: '8', activationHeight: 200 }),
	])
	assert.deepEqual([...redundant], ['later-seqno'], 'at equal height the lower sequence number activated')
}

// ── A single enactment is the activation itself ─────────────────────────────
assert.equal(changedNothingActionIds([proposal({ bundleId: 'solo', seqNo: '7' })]).size, 0)

// ── Which superseded proposals the harbor swallowed ───────────────────────
// The frozen-destination detail is only true of a rotation, and only while the harbor is up.
// The action type is the tripwire: a superseded Defcon really did lose its sequence number to
// something else, and telling its signer the harbor froze a destination would be nonsense.

const rotation = { actionType: 'safe_harbor_address_update', status: 'superseded', unverified: false } as const
assert.equal(harborFrozeDestination(rotation, true), true)
assert.equal(harborFrozeDestination({ ...rotation, unverified: true }, true), false, 'the coordinator is no proof')
assert.equal(harborFrozeDestination(rotation, false), false, 'with the harbor down it lost a race')
assert.equal(
	harborFrozeDestination({ ...rotation, actionType: 'defcon_1' }, true),
	false,
	'a Defcon is applied whatever the harbor is doing',
)
assert.equal(
	harborFrozeDestination({ ...rotation, status: 'enacted' }, true),
	false,
	'an enacted rotation installed its destination — the harbor cannot have been up',
)

console.log('safe-harbor-redundancy: all assertions passed')

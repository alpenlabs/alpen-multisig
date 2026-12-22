import type { FeeRates } from '@/api/fee-rates'

export const FEE_RATE_STEP_SAT_PER_KVB = 100 // 0.1 sat/vB
export const SAT_PER_VB_TO_KVB = 1_000

export type FeePresetKey = 'slow' | 'medium' | 'fast'

export type FeeSelection = { kind: 'preset'; preset: FeePresetKey } | { kind: 'custom'; satPerKvb: number }

/** Fee in sats for `vbytes` virtual bytes, rounded up. */
export function feeSats(satPerKvb: number, vbytes: number): number {
	return Math.ceil((satPerKvb * vbytes) / SAT_PER_VB_TO_KVB)
}

// Keep the full sat/kvB precision when a custom rate is between preset steps.
export function formatSatPerVb(satPerKvb: number): string {
	return (satPerKvb / SAT_PER_VB_TO_KVB).toFixed(3).replace(/0{1,2}$/, '')
}

/** Round custom rates up to the nearest sat/kvB. */
export function parseSatPerVb(input: string): number | null {
	const rate = Number(input)
	if (!Number.isFinite(rate) || rate <= 0) return null

	// Compare in sat/vB to avoid rounding an exact decimal up by a floating-point error.
	const rounded = Math.round(rate * SAT_PER_VB_TO_KVB)

	return rounded / SAT_PER_VB_TO_KVB < rate ? rounded + 1 : rounded
}

/** Resolve the sat/kvB rate for a given selection against the loaded presets. */
export function resolveRate(selection: FeeSelection, presets: FeeRates): number {
	if (selection.kind === 'custom') return selection.satPerKvb
	return presets[selection.preset].satPerKvb
}

/** Clamp a custom sat/kvB value to [minRelay, max]. */
export function clampCustomRate(satPerKvb: number, presets: FeeRates): number {
	return Math.max(presets.minRelaySatPerKvb, Math.min(presets.maxSatPerKvb, satPerKvb))
}

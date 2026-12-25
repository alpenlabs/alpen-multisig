import { useState } from 'react'
import type { ComponentType } from 'react'
import type { AsmRaisePreview, AsmSendPreview } from '@/types/asm-admin'
import type { FeeRates } from '@/api/fee-rates'
import {
	AlertTriangleIcon,
	BoltIcon,
	CheckWhiteIcon,
	ChevronDownIcon,
	GaugeIcon,
	HourglassIcon,
	MinusIcon,
	PlusIcon,
	SlidersIcon,
} from '@/assets/icons'
import type { IconProps } from '@/assets/icons'
import { FEE_RATE_STEP_SAT_PER_KVB, clampCustomRate, formatSatPerVb, parseSatPerVb } from '../model/fee-rate'
import type { FeePresetKey, FeeSelection } from '../model/fee-rate'

type Props = {
	preview: AsmSendPreview | AsmRaisePreview | null
	/** The app could not calculate the fee, for example because the Admin Wallet is empty. */
	unavailable: boolean
	presets: FeeRates
	selection: FeeSelection
	onSelectPreset: (preset: FeePresetKey) => void
	onSetCustomRate: (satPerKvb: number) => void
}

const PRESET_OPTIONS: { key: FeePresetKey; label: string; Icon: ComponentType<IconProps> }[] = [
	{ key: 'slow', label: 'Slow', Icon: HourglassIcon },
	{ key: 'medium', label: 'Medium', Icon: GaugeIcon },
	{ key: 'fast', label: 'Fast', Icon: BoltIcon },
]

function ActiveCheckBadge() {
	return (
		<span
			className="absolute right-1.5 top-1.5 flex h-4 w-4 items-center justify-center rounded-full bg-[#111827]"
			aria-hidden="true"
		>
			<CheckWhiteIcon width={9} height={9} />
		</span>
	)
}

function FeeBreakdownRow({ label, sats }: { label: string; sats: number }) {
	return (
		<div className="flex items-center justify-between px-3 py-2">
			<dt className="text-[#6b7280]">{label}</dt>
			<dd className="m-0 font-medium text-[#111827]">{sats.toLocaleString()} sats</dd>
		</div>
	)
}

export function FeeRateSelector({ preview, unavailable, presets, selection, onSelectPreset, onSetCustomRate }: Props) {
	const [customInput, setCustomInput] = useState('')
	const [isBreakdownOpen, setIsBreakdownOpen] = useState(true)

	const isCustom = selection.kind === 'custom'
	const activeSatPerKvb = isCustom ? selection.satPerKvb : presets[selection.preset].satPerKvb
	const current = preview?.feeRateSatPerKvb === activeSatPerKvb

	function handleCustomChange(raw: string) {
		setCustomInput(raw)
		const parsed = parseSatPerVb(raw)
		if (parsed !== null) {
			onSetCustomRate(parsed)
		}
	}

	function handleCustomBlur() {
		const parsed = parseSatPerVb(customInput)
		if (parsed !== null) {
			setCustomInput(formatSatPerVb(clampCustomRate(parsed, presets)))
		}
	}

	function handleSelectCustom() {
		const val = parseSatPerVb(customInput) ?? activeSatPerKvb
		setCustomInput(formatSatPerVb(val))
		onSetCustomRate(val)
	}

	function handleStepCustom(direction: 1 | -1) {
		const current = parseSatPerVb(customInput) ?? activeSatPerKvb
		const next = clampCustomRate(current + direction * FEE_RATE_STEP_SAT_PER_KVB, presets)
		setCustomInput(formatSatPerVb(next))
		onSetCustomRate(next)
	}

	return (
		<div className="flex flex-col gap-3">
			<div role="radiogroup" aria-label="Network fee rate" className="grid grid-cols-4 gap-2">
				{PRESET_OPTIONS.map(({ key, label, Icon }) => {
					const rate = presets[key]
					const isActive = selection.kind === 'preset' && selection.preset === key
					return (
						<button
							key={key}
							type="button"
							role="radio"
							aria-checked={isActive}
							onClick={() => onSelectPreset(key)}
							className={`relative flex flex-col items-center gap-0.5 rounded-xl border px-2 py-3 transition ${
								isActive
									? 'border-[#111827] bg-[#fafafa] shadow-sm'
									: 'border-[#e5e7eb] bg-white hover:border-[#d1d5db]'
							}`}
						>
							{isActive && <ActiveCheckBadge />}
							<Icon width={18} height={18} className={isActive ? 'text-[#111827]' : 'text-[#9ca3af]'} />
							<span className={`mt-1 text-body-sm font-medium ${isActive ? 'text-[#111827]' : 'text-[#374151]'}`}>
								{label}
							</span>
							<span className={`text-label ${isActive ? 'text-[#374151]' : 'text-[#6b7280]'}`}>
								{formatSatPerVb(rate.satPerKvb)} sat/vB
							</span>
							<span className="text-mono-sm text-[#9ca3af]">
								~{rate.targetBlocks} block{rate.targetBlocks !== 1 ? 's' : ''}
							</span>
						</button>
					)
				})}

				<button
					type="button"
					role="radio"
					aria-checked={isCustom}
					onClick={handleSelectCustom}
					className={`relative flex flex-col items-center gap-0.5 rounded-xl border px-2 py-3 transition ${
						isCustom ? 'border-[#111827] bg-[#fafafa] shadow-sm' : 'border-[#e5e7eb] bg-white hover:border-[#d1d5db]'
					}`}
				>
					{isCustom && <ActiveCheckBadge />}
					<SlidersIcon width={18} height={18} className={isCustom ? 'text-[#111827]' : 'text-[#9ca3af]'} />
					<span className={`mt-1 text-body-sm font-medium ${isCustom ? 'text-[#111827]' : 'text-[#374151]'}`}>
						Custom
					</span>
					<span className={`text-label ${isCustom ? 'text-[#374151]' : 'text-[#6b7280]'}`}>
						{isCustom ? `${formatSatPerVb(activeSatPerKvb)} sat/vB` : '—'}
					</span>
					<span className="text-mono-sm text-[#9ca3af]">manual rate</span>
				</button>
			</div>

			{isCustom && (
				<div className="flex flex-wrap items-center gap-3 rounded-xl border border-[#e5e7eb] bg-[#f9fafb] px-3 py-2.5">
					<label htmlFor="custom-fee-rate" className="text-label font-medium text-[#374151]">
						Custom rate
					</label>
					<div className="flex items-center gap-1.5">
						<button
							type="button"
							aria-label="Decrease fee rate"
							onClick={() => handleStepCustom(-1)}
							className="flex h-8 w-8 items-center justify-center rounded-lg border border-[#e5e7eb] bg-white text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827] active:bg-[#f3f4f6]"
						>
							<MinusIcon width={12} height={12} />
						</button>
						<div className="flex items-center overflow-hidden rounded-lg border border-[#e5e7eb] bg-white transition focus-within:border-[#111827]">
							<input
								id="custom-fee-rate"
								type="text"
								inputMode="decimal"
								autoFocus
								placeholder={formatSatPerVb(activeSatPerKvb)}
								value={customInput}
								onChange={(e) => handleCustomChange(e.target.value)}
								onBlur={handleCustomBlur}
								className="w-16 border-0 bg-transparent px-2.5 py-1.5 text-center text-body-sm font-medium text-[#111827] focus:outline-none"
							/>
							<span className="pr-2.5 text-label text-[#9ca3af]">sat/vB</span>
						</div>
						<button
							type="button"
							aria-label="Increase fee rate"
							onClick={() => handleStepCustom(1)}
							className="flex h-8 w-8 items-center justify-center rounded-lg border border-[#e5e7eb] bg-white text-[#6b7280] transition hover:border-[#d1d5db] hover:text-[#111827] active:bg-[#f3f4f6]"
						>
							<PlusIcon width={12} height={12} />
						</button>
					</div>
					<span className="ml-auto text-mono-sm text-[#9ca3af]">
						step 0.1 · min {formatSatPerVb(presets.minRelaySatPerKvb)} · max {formatSatPerVb(presets.maxSatPerKvb)}
					</span>
				</div>
			)}

			{presets.source === 'fallback' && (
				<div className="flex items-start gap-2 rounded-lg border border-accent-border bg-highlight-surface px-3 py-2.5">
					<AlertTriangleIcon width={14} height={14} className="mt-0.5 shrink-0 text-emphasis-soft" />
					<p className="m-0 text-label leading-relaxed text-emphasis">
						Live fee estimates are unavailable — these rates are a static fallback from the minimum relay fee. Review
						before broadcasting.
					</p>
				</div>
			)}

			{preview && 'minimumFeeSats' in preview ? (
				current ? (
					<dl className="m-0 divide-y divide-[#f3f4f6] rounded-lg border border-[#e5e7eb] bg-white text-body-sm">
						{preview.previousChildTxid && <FeeBreakdownRow label="Previous fee" sats={preview.previousFeeSats} />}
						<FeeBreakdownRow label="Minimum fee" sats={preview.minimumFeeSats} />
						<FeeBreakdownRow label={'New fee · ' + preview.childVbytes + ' vB'} sats={preview.childFeeSats} />
						<FeeBreakdownRow label="Back to Admin Wallet" sats={preview.outputSats} />
					</dl>
				) : (
					<p className="text-body-sm">{unavailable ? 'Unavailable' : 'Updating…'}</p>
				)
			) : (
				<div className="overflow-hidden rounded-lg border border-[#e5e7eb]">
					<button
						type="button"
						aria-expanded={isBreakdownOpen}
						onClick={() => setIsBreakdownOpen((open) => !open)}
						className="flex w-full items-center justify-between bg-[#f9fafb] px-3 py-2.5 transition hover:bg-[#f3f4f6]"
					>
						<span className="flex items-center gap-1.5">
							<ChevronDownIcon
								width={12}
								height={12}
								className={`text-[#9ca3af] transition-transform ${isBreakdownOpen ? '' : '-rotate-90'}`}
							/>
							<span className="text-mono-sm font-semibold uppercase tracking-wider text-[#9ca3af]">Total fee</span>
						</span>
						<span className="text-body-sm font-semibold text-[#111827]">
							{current ? `${preview.totalFeeSats.toLocaleString()} sats` : unavailable ? 'Unavailable' : 'Updating…'}
						</span>
					</button>
					{current && isBreakdownOpen && (
						<dl className="m-0 divide-y divide-[#f3f4f6] border-t border-[#e5e7eb] bg-white text-label">
							<FeeBreakdownRow label={'Commit fee · ' + preview.commitVbytes + ' vB'} sats={preview.commitFeeSats} />
							<FeeBreakdownRow label={'Reveal fee · ' + preview.revealVbytes + ' vB'} sats={preview.revealFeeSats} />
							<FeeBreakdownRow label={'Fee transaction · ' + preview.childVbytes + ' vB'} sats={preview.childFeeSats} />
						</dl>
					)}
				</div>
			)}
		</div>
	)
}

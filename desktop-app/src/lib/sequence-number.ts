// JSON numbers larger than Number.MAX_SAFE_INTEGER can round before reaching the signing command.
// Keep such numbers as decimal text across the webview boundary.
export type SequenceNumber = number | string

export function parseSequenceNumber(value: unknown): SequenceNumber | null {
	if (typeof value === 'number') return Number.isSafeInteger(value) && 0 <= value ? value : null
	if (typeof value !== 'string' || !/^\d{1,20}$/.test(value)) return null
	const number = BigInt(value)

	if (0xffffffffffffffffn < number) return null

	return number <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(number) : number.toString()
}

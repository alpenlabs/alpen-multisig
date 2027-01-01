import { useEffect, useState } from 'react'
import { buildSafeHarborAddressUpdateHex } from '@/api/action-builder'

/**
 * Checks a safe harbor address in Rust while the signer is still filling the form in, by building
 * its action. Returns the reason when Rust refuses the address.
 *
 * Callers pass an empty string until they have something worth checking: the builder is an IPC
 * round trip. The state is cleared before each check, so an error is never left standing under
 * another address.
 */
export function useSafeHarborAddressError(address: string): string | null {
	const [error, setError] = useState<string | null>(null)

	useEffect(() => {
		let cancelled = false
		setError(null)
		if (address.trim().length === 0) return
		void buildSafeHarborAddressUpdateHex({ address: address.trim() }).then((built) => {
			if (!cancelled && !built.ok) setError(built.error)
		})
		return () => {
			cancelled = true
		}
	}, [address])

	return error
}

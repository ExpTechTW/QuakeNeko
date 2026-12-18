/**
 * `v` with `sig` significant digits in plain decimal notation, never
 * scientific, so a column of peaks reads at a glance: 512.3, 12.34, 1.234,
 * 0.003400, 0.000009390. A value of `sig` or more integer digits shows whole
 * (1000, 12345). Zero is "0"; a non-finite value is "—".
 */
export function formatSignificant(v: number, sig = 4): string {
  if (!Number.isFinite(v)) {
    return "—"
  }
  if (v === 0) {
    return "0"
  }
  const digits = Math.max(1, Math.floor(sig))
  if (Math.abs(v) >= 10 ** (digits - 1)) {
    return v.toFixed(0)
  }
  // Round first, so 999.96 becomes 1000 and takes no decimals.
  const rounded = Number(v.toPrecision(digits))
  const magnitude = Number(rounded.toExponential().split("e")[1])
  const decimals = Math.min(100, Math.max(0, digits - 1 - magnitude))
  return rounded.toFixed(decimals)
}

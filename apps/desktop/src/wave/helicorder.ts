import type { Nslc, Station } from "@/engine/client.ts"

/** Smallest step whose labels are at least 14 px apart. The first line is always included. */
export function labelStep(lineHeightPx: number): number {
  if (!(lineHeightPx > 0)) {
    return Number.MAX_SAFE_INTEGER
  }
  return Math.max(1, Math.ceil(14 / lineHeightPx))
}

/** Time under the pointer: the line start plus a fraction of the line. */
export function lineTime(
  lineStart: number,
  fraction: number,
  lineS: number
): number {
  const clamped = Math.min(1, Math.max(0, fraction))
  return lineStart + clamped * lineS
}

/** Now-line offset, extrapolated and kept inside the line. */
export function nowOffset(
  offsetS: number,
  elapsedS: number,
  lineS: number
): number {
  if (!(lineS > 0)) {
    return 0
  }
  const next = offsetS + elapsedS
  if (next <= 0) {
    return 0
  }
  if (next >= lineS) {
    return lineS
  }
  return next
}

/** Line count for a span, capped at 288. */
export function lineCount(spanHours: number, lineMinutes: number): number {
  const count = (spanHours * 60) / lineMinutes
  if (!Number.isFinite(count) || count <= 0) {
    return 1
  }
  return Math.min(288, Math.round(count))
}

/** First channel whose code ends in Z, or the first channel if none does. */
export function defaultChannel(stations: Station[]): Nslc | null {
  let first: Nslc | null = null
  for (const station of stations) {
    for (const channel of station.channels) {
      const nslc: Nslc = {
        net: station.id.net,
        sta: station.id.sta,
        loc: channel.loc,
        cha: channel.cha,
      }
      if (!first) {
        first = nslc
      }
      if (channel.cha.endsWith("Z")) {
        return nslc
      }
    }
  }
  return first
}

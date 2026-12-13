import { stationOf } from "./workspace.ts"

/** Crustal P velocity and Vp/Vs the status bar's S−P distance assumes. */
export const VP_KM_S = 6.0
export const VP_VS = 1.73

/**
 * S−P time of the hovered row's station and the distance it implies,
 * `d = (tS − tP) · Vp / (Vp/Vs − 1)`. Null unless the station has both picks
 * and S comes after P.
 */
export function sMinusP(
  picks: { nslc: string; phase: string; time: number }[],
  nslc: string | null
): { seconds: number; km: number } | null {
  if (nslc === null) {
    return null
  }
  const station = stationOf(nslc)
  let p: number | null = null
  let s: number | null = null
  for (const pick of picks) {
    if (stationOf(pick.nslc) !== station || !Number.isFinite(pick.time)) {
      continue
    }
    if (pick.phase === "P" && p === null) {
      p = pick.time
    } else if (pick.phase === "S" && s === null) {
      s = pick.time
    }
  }
  if (p === null || s === null || !(s > p)) {
    return null
  }
  const seconds = s - p
  return { seconds, km: (seconds * VP_KM_S) / (VP_VS - 1) }
}

/** Unread problems: the log badge count. Never negative. */
export function unreadCount(total: number, seen: number): number {
  return Math.max(0, total - seen)
}

export { clockMs } from "@/event/format.ts"

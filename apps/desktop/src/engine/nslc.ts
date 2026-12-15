import type { Nslc, Station } from "./client.ts"

/**
 * The one set of NSLC parse, format and key helpers. A key is the dotted
 * `NET.STA.LOC.CHA` text; an empty location gives two dots in a row.
 */

/** `NET.STA.LOC.CHA`; an empty location gives two dots in a row. */
export function nslcKey(nslc: Nslc): string {
  return `${nslc.net}.${nslc.sta}.${nslc.loc}.${nslc.cha}`
}

/**
 * Inverse of `nslcKey`. A `--` location reads as empty. Needs exactly four
 * parts with a station and a channel; nothing is trimmed or upper-cased.
 */
export function toNslc(key: string): Nslc | null {
  const parts = key.split(".")
  if (parts.length !== 4) {
    return null
  }
  const [net = "", sta = "", loc = "", cha = ""] = parts
  if (sta === "" || cha === "") {
    return null
  }
  return { net, sta, loc: loc === "--" ? "" : loc, cha }
}

/**
 * The canonical key of user text: `toNslc` of the trimmed text, written back
 * with `nslcKey` (so a `--` location becomes empty), or `null` when it does
 * not parse.
 */
export function normalizeNslcKey(raw: string): string | null {
  const nslc = toNslc(raw.trim())
  return nslc ? nslcKey(nslc) : null
}

/** A location for comparing live channels: trimmed, upper-cased, `--` and `??` read as empty. */
export function normLoc(raw: string): string {
  const trimmed = raw.trim()
  return trimmed === "--" || trimmed === "??" ? "" : trimmed.toUpperCase()
}

/** The key live channel sets use: every part trimmed and upper-cased, the location through `normLoc`. */
export function liveChannelKey(nslc: Nslc): string {
  return `${nslc.net.trim().toUpperCase()}.${nslc.sta.trim().toUpperCase()}.${normLoc(nslc.loc)}.${nslc.cha.trim().toUpperCase()}`
}

/** `NET.STA` of a dotted NSLC (the whole text when it has no dot). */
export function stationKey(nslc: string): string {
  const parts = nslc.split(".")
  return parts.length < 2 ? nslc : `${parts[0]}.${parts[1]}`
}

/**
 * `NET.STA` of an NSLC key. Unlike `stationKey`, it always has the dot: text
 * without one gives `TEXT.`.
 */
export function stationOf(key: string): string {
  const parts = key.split(".")
  return `${parts[0] ?? ""}.${parts[1] ?? ""}`
}

/** `NET.STA` of anything with a network and a station code. */
export function netStaKey(id: { net: string; sta: string }): string {
  return `${id.net}.${id.sta}`
}

/** `NET.STA` of a station. */
export function stationId(station: Pick<Station, "id">): string {
  return netStaKey(station.id)
}

/** The key of every channel the station lists, in its order, duplicates kept. */
export function stationNslcs(
  station: Pick<Station, "id" | "channels">
): string[] {
  return station.channels.map((ch) =>
    nslcKey({
      net: station.id.net,
      sta: station.id.sta,
      loc: ch.loc,
      cha: ch.cha,
    })
  )
}

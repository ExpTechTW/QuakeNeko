import type {
  HistoryFetchTarget,
  HistorySourceCatalog,
  Station,
} from "@/engine/client.ts"
import { stationId, stationNslcs } from "@/engine/nslc.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"

/** The History selection key of a station: `<source id>|<NET.STA>`. */
export function historyStationKey(sourceId: string, st: Station): string {
  return `${sourceId}|${stationId(st)}`
}

/** The source id of a `<source id>|<NET.STA>` history key. */
export function historyKeySource(key: string): string {
  const bar = key.indexOf("|")
  return bar < 0 ? "" : key.slice(0, bar)
}

/**
 * The selected keys whose source History lists. Keys of a disabled source
 * stay selected for when it is enabled again, but are neither counted nor
 * fetched (docs/STATE.md, "History sources").
 */
export function listedHistoryKeys(
  sources: readonly HistorySourceOption[],
  selected: ReadonlySet<string>
): Set<string> {
  const ids = new Set(sources.map((src) => src.id))
  return new Set([...selected].filter((key) => ids.has(historyKeySource(key))))
}

/**
 * One fetch target per source, in source order: the channels of its selected
 * catalog stations, plus `NET.STA.*.*` for a selected FDSN station its
 * catalog does not list. A channel goes to the first source that names it;
 * a source left with no channels is dropped.
 */
export function buildHistoryTargets(
  sources: readonly HistorySourceOption[],
  catalogs: ReadonlyMap<string, HistorySourceCatalog>,
  selected: ReadonlySet<string>
): HistoryFetchTarget[] {
  const targets: HistoryFetchTarget[] = []
  const claimedChannels = new Set<string>()
  for (const src of sources) {
    const cat = catalogs.get(src.id)
    const channels: string[] = []
    const inCatalog = new Set<string>()
    if (cat) {
      for (const st of cat.stations) {
        const code = stationId(st)
        inCatalog.add(code)
        if (!selected.has(historyStationKey(src.id, st))) {
          continue
        }
        for (const nslc of stationNslcs(st)) {
          if (!claimedChannels.has(nslc)) {
            claimedChannels.add(nslc)
            channels.push(nslc)
          }
        }
      }
    }
    // Wildcard global-catalog station picks (`NET.STA.*.*`) are resolved by the
    // backend against FDSN station metadata for the requested `[t0, t1]` span.
    if (src.protocol === "fdsn") {
      const prefix = `${src.id}|`
      for (const key of selected) {
        if (!key.startsWith(prefix)) {
          continue
        }
        const code = key.slice(prefix.length)
        if (inCatalog.has(code) || !code.includes(".")) {
          continue
        }
        const wildcard = `${code}.*.*`
        if (!claimedChannels.has(wildcard)) {
          claimedChannels.add(wildcard)
          channels.push(wildcard)
        }
      }
    }
    if (channels.length > 0) {
      targets.push({ source_id: src.id, channels })
    }
  }
  return targets
}

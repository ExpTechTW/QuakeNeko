/**
 * Multi-source waveform definitions (SeedLink, FDSN Web Services, Winston
 * Wave Server, Earthworm WaveServerV): the types, the presets and the
 * helpers that edit a draft. The engine owns the configured list
 * (`ConfigView.sources`, docs/STATE.md P9).
 */

export type SourceProtocol = "seedlink" | "fdsn" | "winston" | "earthworm"

export const SOURCE_PROTOCOLS: readonly SourceProtocol[] = [
  "seedlink",
  "fdsn",
  "winston",
  "earthworm",
]

export interface DataSourceConfig {
  id: string
  name: string
  protocol: SourceProtocol
  enabled: boolean
  /** Whether to connect this source automatically when the app starts. */
  auto_connect: boolean
  /** `host:port` for SeedLink / Winston / Earthworm, or base URL for FDSN. */
  endpoint: string
  /** Optional paired FDSN base URL for StationXML metadata & archive backfill. */
  fdsn: string
  /** Legacy Taiwan discovery fallback (`TW.*.*.BH?` + `IU.TATO.00.BH?`). */
  discover_taiwan: boolean
  /** Comma/space-separated NSLC wildcard filter (e.g. `TW.*.*.BH?, IU.TATO.00.BH?`). */
  filter: string
  /** Live poll interval in seconds for FDSN / Winston / Earthworm sources. */
  poll_secs: number
  /** Whether to stream real-time waveforms via SeedLink (when protocol is seedlink). */
  use_seedlink: boolean
  /** Whether to query paired FDSN for station metadata & archive backfill. */
  use_fdsn: boolean
}

export interface SourceStatusView {
  id: string
  name: string
  protocol: SourceProtocol
  endpoint: string
  phase: "connecting" | "connected" | "reconnecting" | "error" | "disconnected"
  detail: string
  channels: number
  /** Subscribed NSLC stream keys (`NET.STA.LOC.CHA`) provided by this source. */
  streams?: string[]
  /** Total unique stations advertised by this source's SeedLink server (`INFO STREAMS`). */
  available_stations?: number
}

export interface SourceTestResult {
  ok: boolean
  protocol: SourceProtocol
  endpoint: string
  channels: number
  stations: number
  detail: string
}

export interface HistorySourceOption {
  id: string
  name: string
  protocol: SourceProtocol
  endpoint: string
  filter: string
}

export const SOURCES_STORAGE_KEY = "qn.sources.v1"

export const SOURCE_PRESETS: readonly Omit<
  DataSourceConfig,
  "id" | "enabled" | "auto_connect" | "use_seedlink" | "use_fdsn"
>[] = [
    {
      name: "GEOFON (GFZ)",
      protocol: "seedlink",
      endpoint: "geofon.gfz-potsdam.de:18000",
      fdsn: "https://geofon.gfz-potsdam.de",
      discover_taiwan: false,
      filter: "GE.*.*.BHZ",
      poll_secs: 10,
    },
    {
      name: "Raspberry Shake",
      protocol: "seedlink",
      endpoint: "caps.raspberryshakedata.com:18000",
      fdsn: "https://data.raspberryshake.org",
      discover_taiwan: false,
      filter: "AM.*.*.EHZ",
      poll_secs: 10,
    },
    {
      name: "ETHZ / EIDA",
      protocol: "seedlink",
      endpoint: "eida.ethz.ch:18000",
      fdsn: "https://eida.ethz.ch",
      discover_taiwan: false,
      filter: "CH.*.*.HHZ",
      poll_secs: 10,
    },
    {
      name: "EarthScope FDSN",
      protocol: "fdsn",
      endpoint: "https://service.earthscope.org",
      fdsn: "",
      discover_taiwan: false,
      filter: "TW.*.*.BH?, IU.TATO.00.BH?",
      poll_secs: 15,
    },
    {
      name: "GeoNet (NZ) FDSN",
      protocol: "fdsn",
      endpoint: "https://service.geonet.org.nz",
      fdsn: "",
      discover_taiwan: false,
      filter: "NZ.*.*.HHZ",
      poll_secs: 15,
    },
    {
      name: "Local SeedLink",
      protocol: "seedlink",
      endpoint: "127.0.0.1:18000",
      fdsn: "",
      discover_taiwan: false,
      filter: "",
      poll_secs: 10,
    },
    {
      name: "Local Winston (WWS)",
      protocol: "winston",
      endpoint: "127.0.0.1:16022",
      fdsn: "",
      discover_taiwan: false,
      filter: "",
      poll_secs: 5,
    },
    {
      name: "Local Earthworm",
      protocol: "earthworm",
      endpoint: "127.0.0.1:16022",
      fdsn: "",
      discover_taiwan: false,
      filter: "",
      poll_secs: 5,
    },
  ]

export function protocolLabel(protocol: SourceProtocol): string {
  switch (protocol) {
    case "seedlink":
      return "SeedLink"
    case "fdsn":
      return "FDSN"
    case "winston":
      return "Winston"
    case "earthworm":
      return "Earthworm"
  }
}

export function isSourceProtocol(value: unknown): value is SourceProtocol {
  return (
    typeof value === "string" &&
    (SOURCE_PROTOCOLS as readonly string[]).includes(value)
  )
}

export function normalizeSource(
  raw: Partial<DataSourceConfig>,
  fallbackId = "src-custom"
): DataSourceConfig | null {
  const protocol = isSourceProtocol(raw.protocol) ? raw.protocol : "seedlink"
  const endpoint = typeof raw.endpoint === "string" ? raw.endpoint.trim() : ""
  if (!endpoint) {
    return null
  }
  const name =
    typeof raw.name === "string" && raw.name.trim() !== ""
      ? raw.name.trim()
      : endpoint
  const id =
    typeof raw.id === "string" && raw.id.trim() !== ""
      ? raw.id.trim()
      : fallbackId
  const fdsn = typeof raw.fdsn === "string" ? raw.fdsn.trim() : ""
  const filter = typeof raw.filter === "string" ? raw.filter.trim() : ""
  const pollRaw =
    typeof raw.poll_secs === "number" && Number.isFinite(raw.poll_secs)
      ? Math.round(raw.poll_secs)
      : 10
  let useSeedlink =
    typeof raw.use_seedlink === "boolean"
      ? raw.use_seedlink
      : protocol === "seedlink"
  let useFdsn =
    typeof raw.use_fdsn === "boolean"
      ? raw.use_fdsn
      : protocol === "fdsn" || fdsn !== ""
  if (protocol === "seedlink") {
    if (fdsn === "") {
      useSeedlink = true
      useFdsn = false
    } else if (!useSeedlink && !useFdsn) {
      // Enabled SeedLink+FDSN source can never have both transports off;
      // disabling the whole source is handled by `enabled: false`.
      useSeedlink = true
    }
  } else if (protocol === "fdsn") {
    useSeedlink = false
    useFdsn = true
  } else {
    useSeedlink = false
    if (fdsn === "") {
      useFdsn = false
    }
  }
  return {
    id,
    name,
    protocol,
    enabled: typeof raw.enabled === "boolean" ? raw.enabled : true,
    auto_connect:
      typeof raw.auto_connect === "boolean" ? raw.auto_connect : true,
    endpoint,
    fdsn,
    discover_taiwan: Boolean(raw.discover_taiwan),
    filter,
    poll_secs: Math.min(300, Math.max(3, pollRaw)),
    use_seedlink: useSeedlink,
    use_fdsn: useFdsn,
  }
}

/** True when a source has both SeedLink and a paired FDSN URL that can be toggled independently. */
export function hasDualTransports(
  source: Pick<DataSourceConfig, "protocol" | "fdsn">
): boolean {
  return source.protocol === "seedlink" && source.fdsn.trim() !== ""
}

/**
 * Toggles SeedLink or FDSN on a dual-transport source without ever leaving both
 * off: turning off the last active transport flips to the other one.
 */
export function toggleSourceTransport<T extends DataSourceConfig>(
  source: T,
  target: "seedlink" | "fdsn"
): T {
  if (!hasDualTransports(source)) {
    return source
  }
  if (target === "seedlink") {
    if (source.use_seedlink) {
      return source.use_fdsn
        ? { ...source, use_seedlink: false }
        : { ...source, use_seedlink: false, use_fdsn: true }
    }
    return { ...source, use_seedlink: true }
  }
  if (source.use_fdsn) {
    return source.use_seedlink
      ? { ...source, use_fdsn: false }
      : { ...source, use_seedlink: true, use_fdsn: false }
  }
  return { ...source, use_fdsn: true }
}

/**
 * Reorders `fromId` to the position of `toId` within the enabled subset,
 * preserving the relative positions of disabled sources.
 */
export function reorderEnabledSources<T extends DataSourceConfig>(
  sources: readonly T[],
  fromId: string,
  toId: string
): T[] {
  if (fromId === toId) {
    return [...sources]
  }
  const enabled = sources.filter((s) => s.enabled)
  const fromIdx = enabled.findIndex((s) => s.id === fromId)
  const toIdx = enabled.findIndex((s) => s.id === toId)
  if (fromIdx < 0 || toIdx < 0 || fromIdx === toIdx) {
    return [...sources]
  }
  const moved = enabled[fromIdx]!
  const nextEnabled = [...enabled]
  nextEnabled.splice(fromIdx, 1)
  nextEnabled.splice(toIdx, 0, moved)
  let cursor = 0
  return sources.map((s) => (s.enabled ? nextEnabled[cursor++]! : s))
}

/** History's source when no configured source can be queried. */
const EARTHSCOPE_HISTORY: HistorySourceOption = {
  id: "earthscope-fdsn",
  name: "EarthScope (FDSN)",
  protocol: "fdsn",
  endpoint: "https://service.earthscope.org",
  filter: "TW.*.*.BH?, IU.TATO.00.BH?",
}

/**
 * Extracts queryable historical endpoints from the configured sources:
 * - FDSN, Winston, Earthworm sources directly
 * - SeedLink sources that have a paired `fdsn` base URL
 */
export function historySourcesOf(
  sources: readonly DataSourceConfig[]
): HistorySourceOption[] {
  const out: HistorySourceOption[] = []
  const seen = new Set<string>()
  for (const s of sources) {
    if (
      s.protocol === "fdsn" ||
      s.protocol === "winston" ||
      s.protocol === "earthworm"
    ) {
      const key = `${s.protocol}|${s.endpoint}|${s.filter}`
      if (!seen.has(key)) {
        seen.add(key)
        out.push({
          id: s.id,
          name: `${s.name} (${protocolLabel(s.protocol)})`,
          protocol: s.protocol,
          endpoint: s.endpoint,
          filter: s.filter,
        })
      }
    } else if (s.protocol === "seedlink" && s.fdsn.trim() !== "") {
      const key = `fdsn|${s.fdsn.trim()}|${s.filter}`
      if (!seen.has(key)) {
        seen.add(key)
        out.push({
          id: `${s.id}-fdsn`,
          name: `${s.name} (FDSN)`,
          protocol: "fdsn",
          endpoint: s.fdsn.trim(),
          filter: s.filter,
        })
      }
    }
  }
  if (out.length === 0) {
    out.push({ ...EARTHSCOPE_HISTORY })
  }
  return out
}

/**
 * The fallback sources of a history fetch: every enabled source with FDSN on
 * (`use_fdsn`), in configured order, named as in `historySourcesOf` (the
 * FDSN of a SeedLink source is `<id>-fdsn`). For a station whose chosen
 * source gives no samples the engine tries these in order, skipping sources
 * the station already tried. Duplicate endpoints keep the first.
 */
export function historyFallbacksOf(
  sources: readonly DataSourceConfig[]
): Pick<HistorySourceOption, "id" | "name" | "endpoint">[] {
  const out: Pick<HistorySourceOption, "id" | "name" | "endpoint">[] = []
  const seen = new Set<string>()
  for (const s of sources) {
    if (!s.enabled || !s.use_fdsn) {
      continue
    }
    const endpoint = (s.protocol === "fdsn" ? s.endpoint : s.fdsn).trim()
    if (endpoint === "") {
      continue
    }
    const key = endpoint.replace(/\/+$/, "").toLowerCase()
    if (seen.has(key)) {
      continue
    }
    seen.add(key)
    out.push(
      s.protocol === "fdsn"
        ? { id: s.id, name: `${s.name} (${protocolLabel("fdsn")})`, endpoint }
        : { id: `${s.id}-fdsn`, name: `${s.name} (FDSN)`, endpoint }
    )
  }
  return out
}

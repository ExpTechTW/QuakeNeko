/**
 * Configurable multi-source waveform definitions (SeedLink, FDSN Web Services,
 * Winston Wave Server, Earthworm WaveServerV) persisted in localStorage.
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
}

export interface SourceStatusView {
  id: string
  name: string
  protocol: SourceProtocol
  endpoint: string
  phase: "connecting" | "connected" | "reconnecting" | "error" | "disconnected"
  detail: string
  channels: number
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

export const DEFAULT_TAIWAN_SOURCE: DataSourceConfig = {
  id: "earthscope-tw",
  name: "EarthScope",
  protocol: "seedlink",
  enabled: true,
  endpoint: "rtserve.earthscope.org:18000",
  fdsn: "https://service.earthscope.org",
  discover_taiwan: true,
  filter: "TW.*.*.BH?, IU.TATO.00.BH?",
  poll_secs: 10,
}

export const SOURCE_PRESETS: readonly Omit<DataSourceConfig, "id" | "enabled">[] =
  [
    {
      name: "EarthScope (Taiwan)",
      protocol: "seedlink",
      endpoint: "rtserve.earthscope.org:18000",
      fdsn: "https://service.earthscope.org",
      discover_taiwan: true,
      filter: "TW.*.*.BH?, IU.TATO.00.BH?",
      poll_secs: 10,
    },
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
  return {
    id,
    name,
    protocol,
    enabled: typeof raw.enabled === "boolean" ? raw.enabled : true,
    endpoint,
    fdsn,
    discover_taiwan: Boolean(raw.discover_taiwan),
    filter,
    poll_secs: Math.min(300, Math.max(3, pollRaw)),
  }
}

export function readSources(
  storage: Pick<Storage, "getItem"> | null = defaultStorage()
): DataSourceConfig[] {
  if (!storage) {
    return [{ ...DEFAULT_TAIWAN_SOURCE }]
  }
  try {
    const text = storage.getItem(SOURCES_STORAGE_KEY)
    if (!text) {
      return [{ ...DEFAULT_TAIWAN_SOURCE }]
    }
    const parsed: unknown = JSON.parse(text)
    if (!Array.isArray(parsed)) {
      return [{ ...DEFAULT_TAIWAN_SOURCE }]
    }
    const seen = new Set<string>()
    const out: DataSourceConfig[] = []
    for (let i = 0; i < parsed.length; i += 1) {
      const item = parsed[i]
      if (!item || typeof item !== "object") {
        continue
      }
      const norm = normalizeSource(
        item as Partial<DataSourceConfig>,
        `src-${i + 1}`
      )
      if (!norm) {
        continue
      }
      if (seen.has(norm.id)) {
        norm.id = `${norm.id}-${i + 1}`
      }
      seen.add(norm.id)
      out.push(norm)
    }
    return out.length > 0 ? out : [{ ...DEFAULT_TAIWAN_SOURCE }]
  } catch {
    return [{ ...DEFAULT_TAIWAN_SOURCE }]
  }
}

export function writeSources(
  sources: DataSourceConfig[],
  storage: Pick<Storage, "setItem"> | null = defaultStorage()
): void {
  if (!storage) {
    return
  }
  try {
    storage.setItem(SOURCES_STORAGE_KEY, JSON.stringify(sources))
  } catch {
    // Ignore quota / private-mode storage errors.
  }
}

/** True when the list is just the unmodified default Taiwan SeedLink source. */
export function isDefaultSingleTaiwan(sources: DataSourceConfig[]): boolean {
  if (sources.length !== 1) {
    return false
  }
  const s = sources[0]
  return (
    s !== undefined &&
    s.enabled &&
    s.protocol === "seedlink" &&
    s.endpoint === DEFAULT_TAIWAN_SOURCE.endpoint &&
    s.fdsn === DEFAULT_TAIWAN_SOURCE.fdsn &&
    s.discover_taiwan === DEFAULT_TAIWAN_SOURCE.discover_taiwan &&
    s.filter === DEFAULT_TAIWAN_SOURCE.filter
  )
}

/**
 * Extracts queryable historical endpoints from the configured sources:
 * - FDSN, Winston, Earthworm sources directly
 * - SeedLink sources that have a paired `fdsn` base URL
 */
export function historySourcesOf(
  sources: DataSourceConfig[]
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
    out.push({
      id: "earthscope-fdsn",
      name: "EarthScope (FDSN)",
      protocol: "fdsn",
      endpoint: DEFAULT_TAIWAN_SOURCE.fdsn,
      filter: DEFAULT_TAIWAN_SOURCE.filter,
    })
  }
  return out
}

function defaultStorage(): Storage | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

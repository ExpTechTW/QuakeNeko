import { describe, expect, it } from "vitest"

import {
  activeSourcesSignature,
  DEFAULT_EXPTECH_SOURCE,
  DEFAULT_SOURCES,
  DEFAULT_TAIWAN_SOURCE,
  historySourcesOf,
  isBuiltinSource,
  isDefaultSingleTaiwan,
  normalizeSource,
  readSources,
  reorderEnabledSources,
  SOURCES_STORAGE_KEY,
  startupSourcesOf,
  toggleSourceTransport,
  writeSources,
  type DataSourceConfig,
} from "./sources.ts"

function memStorage(initial: Record<string, string> = {}) {
  const map = new Map(Object.entries(initial))
  return {
    getItem(k: string) {
      return map.get(k) ?? null
    },
    setItem(k: string, v: string) {
      map.set(k, v)
    },
  }
}

describe("sources config", () => {
  it("defaults to EarthScope Taiwan + ExpTech Studio when storage is missing or invalid", () => {
    expect(readSources(null)).toEqual([...DEFAULT_SOURCES])
    expect(readSources(memStorage({ [SOURCES_STORAGE_KEY]: "{" }))).toEqual([
      DEFAULT_TAIWAN_SOURCE,
      DEFAULT_EXPTECH_SOURCE,
    ])
    expect(isBuiltinSource(DEFAULT_TAIWAN_SOURCE)).toBe(true)
    expect(isBuiltinSource(DEFAULT_EXPTECH_SOURCE)).toBe(true)
    expect(isDefaultSingleTaiwan([DEFAULT_TAIWAN_SOURCE])).toBe(true)
    expect(isDefaultSingleTaiwan(readSources(null))).toBe(false)
  })

  it("adopts existing ExpTech Studio without duplicating and preserves disabled state", () => {
    const storage = memStorage()
    writeSources(
      [
        { ...DEFAULT_TAIWAN_SOURCE, enabled: false },
        normalizeSource(
          {
            id: "src-manual-exptech",
            name: "ExpTech Studio",
            protocol: "seedlink",
            endpoint: "seedlink.exptech.dev:18000",
            fdsn: "https://fdsn.exptech.dev",
          },
          "src-manual-exptech"
        )!,
      ],
      storage
    )
    const back = readSources(storage)
    expect(back).toHaveLength(2)
    expect(back[0]?.id).toBe("earthscope-tw")
    expect(back[0]?.enabled).toBe(false)
    expect(back[0]?.auto_connect).toBe(true)
    expect(back[1]?.id).toBe("exptech-studio")
    expect(back[1]?.fdsn).toBe("https://fdsn.exptech.dev")
    expect(isBuiltinSource(back[1]!)).toBe(true)
  })

  it("persists auto_connect and filters startup sources by enabled && auto_connect", () => {
    const storage = memStorage()
    writeSources(
      [
        { ...DEFAULT_TAIWAN_SOURCE, enabled: true, auto_connect: true },
        { ...DEFAULT_EXPTECH_SOURCE, enabled: true, auto_connect: false },
        normalizeSource(
          {
            id: "disabled-auto",
            name: "Disabled",
            protocol: "seedlink",
            enabled: false,
            auto_connect: true,
            endpoint: "127.0.0.1:18000",
          },
          "disabled-auto"
        )!,
      ],
      storage
    )
    const back = readSources(storage)
    expect(back[1]?.auto_connect).toBe(false)
    expect(startupSourcesOf(back).map((s) => s.id)).toEqual(["earthscope-tw"])
  })

  it("round-trips multiple protocols, preserves built-ins, and clamps poll interval", () => {
    const storage = memStorage()
    const list: DataSourceConfig[] = [
      DEFAULT_TAIWAN_SOURCE,
      DEFAULT_EXPTECH_SOURCE,
      normalizeSource(
        {
          id: "geofon",
          name: "GEOFON",
          protocol: "seedlink",
          endpoint: "geofon.gfz-potsdam.de:18000",
          fdsn: "https://geofon.gfz-potsdam.de",
          filter: "GE.*.*.BHZ",
        },
        "geofon"
      )!,
      normalizeSource(
        {
          id: "wws",
          name: "Local WWS",
          protocol: "winston",
          endpoint: "127.0.0.1:16022",
          poll_secs: 1,
        },
        "wws"
      )!,
    ]
    writeSources(list, storage)
    const back = readSources(storage)
    expect(back).toHaveLength(4)
    expect(back[3]?.poll_secs).toBe(3)
    expect(isBuiltinSource(back[2]!)).toBe(false)
    expect(isDefaultSingleTaiwan(back)).toBe(false)
  })

  it("extracts historical query sources from FDSN, WaveServer, and paired SeedLink", () => {
    const list: DataSourceConfig[] = [
      DEFAULT_TAIWAN_SOURCE,
      {
        id: "wws",
        name: "Local WWS",
        protocol: "winston",
        enabled: true,
        auto_connect: true,
        endpoint: "127.0.0.1:16022",
        fdsn: "",
        discover_taiwan: false,
        filter: "TW.*.*.BHZ",
        poll_secs: 5,
        use_seedlink: false,
        use_fdsn: false,
      },
      {
        id: "sl-nofdsn",
        name: "Bare SeedLink",
        protocol: "seedlink",
        enabled: true,
        auto_connect: true,
        endpoint: "127.0.0.1:18000",
        fdsn: "",
        discover_taiwan: false,
        filter: "",
        poll_secs: 10,
        use_seedlink: true,
        use_fdsn: false,
      },
    ]
    const history = historySourcesOf(list)
    expect(history.map((h) => [h.protocol, h.endpoint])).toEqual([
      ["fdsn", "https://service.earthscope.org"],
      ["winston", "127.0.0.1:16022"],
    ])
  })

  it("toggles SeedLink/FDSN independently without ever turning both off", () => {
    const both = DEFAULT_EXPTECH_SOURCE
    expect(both.use_seedlink).toBe(true)
    expect(both.use_fdsn).toBe(true)

    const fdsnOnly = toggleSourceTransport(both, "seedlink")
    expect(fdsnOnly.use_seedlink).toBe(false)
    expect(fdsnOnly.use_fdsn).toBe(true)

    // Trying to turn off FDSN when SeedLink is already off flips to SeedLink-only.
    const slOnly = toggleSourceTransport(fdsnOnly, "fdsn")
    expect(slOnly.use_seedlink).toBe(true)
    expect(slOnly.use_fdsn).toBe(false)

    // Trying to turn off SeedLink when FDSN is off flips back to FDSN-only.
    const backFdsn = toggleSourceTransport(slOnly, "seedlink")
    expect(backFdsn.use_seedlink).toBe(false)
    expect(backFdsn.use_fdsn).toBe(true)

    // Turning on SeedLink while FDSN is on re-enables both.
    const bothAgain = toggleSourceTransport(backFdsn, "seedlink")
    expect(bothAgain.use_seedlink).toBe(true)
    expect(bothAgain.use_fdsn).toBe(true)
  })

  it("reorders enabled sources for FDSN priority and ignores disabled/auto_connect in active signature", () => {
    const base: DataSourceConfig[] = [
      DEFAULT_TAIWAN_SOURCE,
      DEFAULT_EXPTECH_SOURCE,
      normalizeSource(
        {
          id: "disabled-one",
          name: "Disabled",
          protocol: "seedlink",
          enabled: false,
          endpoint: "127.0.0.1:18000",
        },
        "disabled-one"
      )!,
    ]
    const reordered = reorderEnabledSources(
      base,
      "exptech-studio",
      "earthscope-tw"
    )
    expect(reordered.map((s) => s.id)).toEqual([
      "exptech-studio",
      "earthscope-tw",
      "disabled-one",
    ])
    expect(activeSourcesSignature(reordered)).not.toBe(
      activeSourcesSignature(base)
    )

    // Editing a disabled source or toggling auto_connect does not alter active signature.
    const tweakedDisabled = base.map((s) =>
      s.id === "disabled-one"
        ? { ...s, name: "Renamed", endpoint: "127.0.0.1:18001" }
        : { ...s, auto_connect: false }
    )
    expect(activeSourcesSignature(tweakedDisabled)).toBe(
      activeSourcesSignature(base)
    )
  })
})

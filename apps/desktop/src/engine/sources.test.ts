import { describe, expect, it } from "vitest"

import {
  activeSourcesSignature,
  addSavedSubscriptions,
  DEFAULT_EXPTECH_SOURCE,
  DEFAULT_SOURCES,
  DEFAULT_TAIWAN_SOURCE,
  historyFallbacksOf,
  historySourcesOf,
  inferSubscriptionsFromRows,
  isBuiltinSource,
  isDefaultSingleTaiwan,
  normalizeSource,
  readSavedSubscriptions,
  readSources,
  removeSavedSubscriptions,
  reorderEnabledSources,
  SOURCES_STORAGE_KEY,
  startupSourcesOf,
  toggleSourceTransport,
  writeSavedSubscriptions,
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

  it("lists enabled FDSN sources in configured order as history fallbacks", () => {
    const base = DEFAULT_TAIWAN_SOURCE
    const list: DataSourceConfig[] = [
      { ...DEFAULT_EXPTECH_SOURCE },
      {
        ...base,
        id: "off",
        name: "Off",
        enabled: false,
        fdsn: "https://off.example",
      },
      {
        ...base,
        id: "sl-only",
        name: "SL only",
        use_fdsn: false,
        fdsn: "https://sl.example",
      },
      {
        ...base,
        id: "geofon",
        name: "GEOFON",
        protocol: "fdsn",
        endpoint: " https://geofon.example/ ",
        fdsn: "",
        use_seedlink: false,
      },
      { ...base },
      // Same FDSN as EarthScope with a trailing slash: kept once.
      {
        ...base,
        id: "earthscope-copy",
        fdsn: "https://SERVICE.earthscope.org/",
      },
      {
        ...base,
        id: "ws",
        name: "Winston",
        protocol: "winston",
        endpoint: "127.0.0.1:16022",
        fdsn: "",
        use_seedlink: false,
        use_fdsn: false,
      },
    ]
    expect(historyFallbacksOf(list)).toEqual([
      {
        id: "exptech-studio-fdsn",
        name: "ExpTech Studio (FDSN)",
        endpoint: "https://fdsn.exptech.dev",
      },
      {
        id: "geofon",
        name: "GEOFON (FDSN)",
        endpoint: "https://geofon.example/",
      },
      {
        id: "earthscope-tw-fdsn",
        name: "EarthScope (FDSN)",
        endpoint: "https://service.earthscope.org",
      },
    ])
    // The ids match the history picker's, so a station's chosen source is
    // recognised in the fallback list.
    const pickerIds = historySourcesOf(list).map((h) => h.id)
    expect(pickerIds).toContain("exptech-studio-fdsn")
    expect(pickerIds).toContain("earthscope-tw-fdsn")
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

  it("persists, removes, and infers live channel subscriptions from legacy rows", () => {
    const store = memStorage()
    expect(readSavedSubscriptions(store)).toBeNull()

    addSavedSubscriptions(
      ["JP.YOJ.--.BHZ", "JP.YOJ..BHE", "JP.YOJ..BHZ", "bad"],
      store
    )
    expect(readSavedSubscriptions(store)).toEqual([
      "JP.YOJ..BHE",
      "JP.YOJ..BHZ",
    ])

    removeSavedSubscriptions(["JP.YOJ..BHE"], store)
    expect(readSavedSubscriptions(store)).toEqual(["JP.YOJ..BHZ"])

    writeSavedSubscriptions([], store)
    expect(readSavedSubscriptions(store)).toEqual([])

    const inferred = inferSubscriptionsFromRows(
      [
        "TW.NACB..BHZ",
        "JP.YOJ..BHZ",
        "HK.HKPS..BHZ",
        "HK.HKPS.00.BHZ",
        "ES.OFFLINE.00.SNZ",
      ],
      [
        {
          net: "TW",
          sta: "NACB",
          channels: ["TW.NACB..BHE", "TW.NACB..BHN", "TW.NACB..BHZ"],
          subscribed: true,
        },
        {
          net: "JP",
          sta: "YOJ",
          channels: ["JP.YOJ..BHE", "JP.YOJ..BHN", "JP.YOJ..BHZ"],
          subscribed: false,
        },
        {
          net: "HK",
          sta: "HKPS",
          channels: [
            "HK.HKPS..BHE",
            "HK.HKPS..BHN",
            "HK.HKPS..BHZ",
            "HK.HKPS..HHZ",
            "HK.HKPS.00.BHE",
            "HK.HKPS.00.BHN",
            "HK.HKPS.00.BHZ",
          ],
          subscribed: false,
        },
      ]
    )
    expect(inferred).toEqual([
      "HK.HKPS..BHE",
      "HK.HKPS..BHN",
      "HK.HKPS..BHZ",
      "HK.HKPS.00.BHE",
      "HK.HKPS.00.BHN",
      "HK.HKPS.00.BHZ",
      "JP.YOJ..BHE",
      "JP.YOJ..BHN",
      "JP.YOJ..BHZ",
    ])
  })
})

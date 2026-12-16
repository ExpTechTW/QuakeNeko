import { describe, expect, it } from "vitest"

import type { SourceStatusView, Station } from "@/engine/client.ts"
import {
  allAccelOf,
  allChannelsOf,
  allChannelsShown,
  allHorizontalsOf,
  allPrimaryThreeOf,
  allVelocityOf,
  allVerticalsOf,
  availableBandsOf,
  availableSensorsOf,
  channelsOf,
  DEFAULT_CHANNEL_FILTER,
  distanceText,
  filterStations,
  instrumentsOf,
  networksOf,
  preferredChannelsForStation,
  sameChannelSet,
  selectChannels,
  shownStationsOf,
  sourcesOf,
  stationsByDistance,
  threeComponentsOf,
  verticalChannelsOf,
  verticalsOf,
} from "./channels.ts"

const nacb: Station = {
  id: { net: "TW", sta: "NACB" },
  name: "Nanao",
  channels: [
    { loc: "", cha: "BHE" },
    { loc: "", cha: "BHN" },
    { loc: "", cha: "BHZ" },
    { loc: "", cha: "HHZ" },
    { loc: "", cha: "HH1" },
  ],
}
const tato: Station = {
  id: { net: "IU", sta: "TATO" },
  name: "Taipei, Taiwan",
  channels: [
    { loc: "10", cha: "LH2" },
    { loc: "00", cha: "BHZ" },
  ],
}
const kmnb: Station = {
  id: { net: "TW", sta: "KMNB" },
  name: "Kinmen",
  channels: [],
}

it("groups channels into instruments, Z N E first", () => {
  expect(instrumentsOf(nacb)).toEqual([
    {
      loc: "",
      band: "BH",
      label: "BH",
      components: [
        { code: "Z", nslc: "TW.NACB..BHZ" },
        { code: "N", nslc: "TW.NACB..BHN" },
        { code: "E", nslc: "TW.NACB..BHE" },
      ],
    },
    {
      loc: "",
      band: "HH",
      label: "HH",
      components: [
        { code: "Z", nslc: "TW.NACB..HHZ" },
        { code: "1", nslc: "TW.NACB..HH1" },
      ],
    },
  ])
  expect(instrumentsOf(tato).map((item) => item.label)).toEqual([
    "10 LH",
    "00 BH",
  ])
})

it("picks verticals and three components from the first instrument", () => {
  expect(verticalsOf(nacb)).toEqual(["TW.NACB..BHZ"])
  expect(verticalsOf(tato)).toEqual(["IU.TATO.00.BHZ"])
  expect(verticalsOf(kmnb)).toEqual([])
  expect(threeComponentsOf(nacb)).toEqual([
    "TW.NACB..BHZ",
    "TW.NACB..BHN",
    "TW.NACB..BHE",
  ])
  expect(channelsOf(nacb)).toHaveLength(5)
})

it("groups networks in first-seen order", () => {
  expect(
    networksOf([nacb, tato, kmnb]).map((group) => [
      group.net,
      group.stations.length,
    ])
  ).toEqual([
    ["TW", 2],
    ["IU", 1],
  ])
})

it("searches code, name and channel", () => {
  const all = [nacb, tato, kmnb]
  expect(filterStations(all, "")).toBe(all)
  expect(filterStations(all, "tw.na")).toEqual([nacb])
  expect(filterStations(all, "kinmen")).toEqual([kmnb])
  expect(filterStations(all, "lh2")).toEqual([tato])
  expect(filterStations(all, "00 bhz")).toEqual([tato])
})

it("collects all channels, all verticals, and detects full channel display", () => {
  const stations = [nacb, tato, kmnb]
  const all = allChannelsOf(stations)
  expect(all).toEqual([
    "TW.NACB..BHZ",
    "TW.NACB..BHN",
    "TW.NACB..BHE",
    "TW.NACB..HHZ",
    "TW.NACB..HH1",
    "IU.TATO.10.LH2",
    "IU.TATO.00.BHZ",
  ])
  expect(allVerticalsOf(stations)).toEqual(["TW.NACB..BHZ", "IU.TATO.00.BHZ"])
  expect(allPrimaryThreeOf(stations)).toEqual([
    "TW.NACB..BHZ",
    "TW.NACB..BHN",
    "TW.NACB..BHE",
    "IU.TATO.10.LH2",
  ])
  expect(allHorizontalsOf(stations)).toEqual([
    "TW.NACB..BHN",
    "TW.NACB..BHE",
    "TW.NACB..HH1",
    "IU.TATO.10.LH2",
  ])
  expect(allVelocityOf(stations)).toEqual(all)
  expect(
    allAccelOf([
      {
        id: { net: "ET", sta: "KHH1" },
        name: "Kaohsiung",
        channels: [
          { loc: "", cha: "SHZ" },
          { loc: "", cha: "ENZ" },
          { loc: "", cha: "ENN" },
        ],
      },
    ])
  ).toEqual(["ET.KHH1..ENZ", "ET.KHH1..ENN"])
  expect(
    shownStationsOf([{ nslc: "TW.NACB..BHZ", kind: "wave" }], stations)
  ).toEqual([nacb])
  expect(sameChannelSet([], [])).toBe(true)
  expect(
    sameChannelSet([{ nslc: "TW.NACB..BHZ", kind: "wave" }], ["TW.NACB..BHZ"])
  ).toBe(true)
  expect(
    allChannelsShown(
      allVerticalsOf(stations).map((nslc) => ({ nslc, kind: "wave" })),
      stations
    )
  ).toBe(false)
  expect(
    allChannelsShown(
      all.map((nslc) => ({ nslc, kind: "spectrogram" })),
      stations
    )
  ).toBe(true)
  expect(allChannelsShown([], [])).toBe(false)
})

it("composes component, sensor, band, and primary-only channel filters", () => {
  const khh1: Station = {
    id: { net: "ET", sta: "KHH1" },
    name: "Kaohsiung",
    channels: [
      { loc: "", cha: "SHZ" },
      { loc: "", cha: "SHN" },
      { loc: "", cha: "SHE" },
      { loc: "", cha: "ENZ" },
      { loc: "", cha: "ENN" },
      { loc: "", cha: "ENE" },
    ],
  }
  const mixed = [nacb, khh1]
  expect(availableSensorsOf(mixed)).toEqual(["velocity", "accel"])
  expect(availableBandsOf(mixed)).toEqual(["broadband", "high", "short"])

  expect(
    selectChannels(mixed, {
      ...DEFAULT_CHANNEL_FILTER,
      component: "z",
      sensor: "velocity",
    })
  ).toEqual(["TW.NACB..BHZ", "TW.NACB..HHZ", "ET.KHH1..SHZ"])

  expect(
    selectChannels(mixed, {
      ...DEFAULT_CHANNEL_FILTER,
      component: "z",
      sensor: "velocity",
      primaryOnly: true,
    })
  ).toEqual(["TW.NACB..BHZ", "ET.KHH1..SHZ"])

  expect(
    selectChannels(mixed, {
      ...DEFAULT_CHANNEL_FILTER,
      component: "z",
      sensor: "accel",
    })
  ).toEqual(["ET.KHH1..ENZ"])

  expect(
    selectChannels(mixed, {
      ...DEFAULT_CHANNEL_FILTER,
      component: "horizontal",
      sensor: "accel",
    })
  ).toEqual(["ET.KHH1..ENN", "ET.KHH1..ENE"])

  expect(
    selectChannels(mixed, {
      ...DEFAULT_CHANNEL_FILTER,
      component: "z",
      band: "broadband",
    })
  ).toEqual(["TW.NACB..BHZ"])
})

it("groups stations by top-level source and scopes each source to its streams", () => {
  const nacbScoped: Station = {
    id: { net: "TW", sta: "NACB" },
    name: "Nanao",
    channels: [
      { loc: "", cha: "BHZ" },
      { loc: "", cha: "BHN" },
    ],
  }
  const tao1: Station = {
    id: { net: "XX", sta: "TAO1" },
    name: "Taoyuan",
    lat: 24.9293,
    lon: 121.3168,
    channels: [{ loc: "00", cha: "EHZ" }],
  }
  const sources: SourceStatusView[] = [
    {
      id: "earthscope-tw",
      name: "EarthScope",
      protocol: "seedlink",
      endpoint: "rtserve.earthscope.org:18000",
      phase: "connected",
      detail: "",
      channels: 2,
      streams: ["TW.NACB..BHZ", "IU.TATO.00.BHZ"],
    },
    {
      id: "exptech-studio",
      name: "ExpTech Studio",
      protocol: "seedlink",
      endpoint: "seedlink.exptech.dev:18000",
      phase: "connected",
      detail: "",
      channels: 3,
      streams: ["TW.NACB..BHN", "IU.TATO.10.LH2", "XX.TAO1.00.EHZ"],
    },
  ]
  const grouped = sourcesOf([nacbScoped, tato, tao1], sources)
  expect(grouped.map((g) => g.name)).toEqual(["EarthScope", "ExpTech Studio"])
  expect(
    grouped[0]?.stations.map((s) => [s.id.sta, s.channels.map((c) => c.cha)])
  ).toEqual([
    ["NACB", ["BHZ"]],
    ["TATO", ["BHZ"]],
  ])
  expect(
    grouped[1]?.stations.map((s) => [s.id.sta, s.channels.map((c) => c.cha)])
  ).toEqual([
    ["NACB", ["BHN"]],
    ["TATO", ["LH2"]],
    ["TAO1", ["EHZ"]],
  ])
  expect(sourcesOf([nacb, tato], [])).toEqual([])
})

it("prefers seismic channels when subscribing a whole station", () => {
  expect(
    preferredChannelsForStation([
      "TW.NACB..BHZ",
      "TW.NACB..LDO",
      "TW.NACB.00.hnz",
      "TW.NACB..EHZ",
      "TW.NACB..SLN",
      "TW.NACB..BHZX",
      "TW.NACB..VMZ",
    ])
  ).toEqual(["TW.NACB..BHZ", "TW.NACB.00.hnz", "TW.NACB..EHZ", "TW.NACB..SLN"])
  const other = ["TW.NACB..LDO", "TW.NACB..VMZ"]
  const kept = preferredChannelsForStation(other)
  expect(kept).toEqual(other)
  expect(kept).not.toBe(other)
  expect(preferredChannelsForStation([])).toEqual([])
})

it("keeps every channel ending in Z, else the first channel", () => {
  expect(
    verticalChannelsOf(["TW.NACB..BHE", "TW.NACB..BHZ", "TW.NACB.00.hhz"])
  ).toEqual(["TW.NACB..BHZ", "TW.NACB.00.hhz"])
  expect(verticalChannelsOf(["TW.YHNB..BH1", "TW.YHNB..BH2"])).toEqual([
    "TW.YHNB..BH1",
  ])
  expect(verticalChannelsOf([])).toEqual([])
})

describe("stationsByDistance", () => {
  const at = (sta: string, lat?: number, lon?: number): Station => ({
    id: { net: "TW", sta },
    name: sta,
    lat,
    lon,
    channels: [{ loc: "", cha: "BHZ" }],
  })
  // An epicentre off Hualien; 0.1° of latitude is about 11.1 km.
  const EPI = { lat: 24.0, lon: 121.6 }

  it("puts the nearest station first, with its distance", () => {
    const list = stationsByDistance(
      [
        at("TATO", 24.975, 121.497),
        at("NACB", 24.08, 121.6),
        at("HWAB", 23.9, 121.55),
      ],
      EPI
    )
    expect(list.map((item) => item.station.id.sta)).toEqual([
      "NACB",
      "HWAB",
      "TATO",
    ])
    expect(list[0]?.km).toBeCloseTo(8.9, 1)
    expect(distanceText(list[0]?.km ?? 0)).toBe("9 km")
    expect(distanceText(list[2]?.km ?? 0)).toBe("109 km")
  })

  it("lists stations without coordinates last, in the order given", () => {
    const list = stationsByDistance(
      [at("ZZZZ"), at("NACB", 24.08, 121.6), at("AAAA", Number.NaN, 121.6)],
      EPI
    )
    expect(list.map((item) => [item.station.id.sta, item.km === null])).toEqual(
      [
        ["NACB", false],
        ["ZZZZ", true],
        ["AAAA", true],
      ]
    )
  })

  it("orders equal distances by code and leaves the input alone", () => {
    const input = [at("SSLB", 24.1, 121.6), at("NACB", 24.1, 121.6)]
    const list = stationsByDistance(input, EPI)
    expect(list.map((item) => item.station.id.sta)).toEqual(["NACB", "SSLB"])
    expect(input.map((station) => station.id.sta)).toEqual(["SSLB", "NACB"])
  })
})

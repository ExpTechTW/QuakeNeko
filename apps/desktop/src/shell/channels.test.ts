import { expect, it } from "vitest"

import type { Station } from "@/engine/client.ts"
import {
  allChannelsOf,
  allChannelsShown,
  allVerticalsOf,
  channelsOf,
  filterStations,
  instrumentsOf,
  networksOf,
  threeComponentsOf,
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

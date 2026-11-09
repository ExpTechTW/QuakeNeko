import { expect, it } from "vitest"

import type { Station } from "@/engine/client.ts"
import {
  defaultChannel,
  labelStep,
  lineCount,
  lineTime,
  nowOffset,
} from "./helicorder.ts"

it("spaces line labels by at least 14 px and always keeps the first", () => {
  expect(labelStep(28)).toBe(1)
  expect(labelStep(14)).toBe(1)
  expect(labelStep(13.9)).toBe(2)
  expect(labelStep(7)).toBe(2)
  expect(labelStep(4)).toBe(4)
  expect(labelStep(0)).toBe(Number.MAX_SAFE_INTEGER)
  expect(0 % labelStep(0)).toBe(0)
  expect(1 % labelStep(7)).not.toBe(0)
})

it("reads the hover time from the line start", () => {
  expect(lineTime(1_700_000_000, 0.25, 900)).toBe(1_700_000_225)
  expect(lineTime(100, 0, 900)).toBe(100)
  expect(lineTime(100, 1, 600)).toBe(700)
  expect(lineTime(100, 1.4, 600)).toBe(700)
  expect(lineTime(100, -0.2, 600)).toBe(100)
})

it("keeps the extrapolated now line inside the line", () => {
  expect(nowOffset(300, 10, 900)).toBe(310)
  expect(nowOffset(890, 20, 900)).toBe(900)
  expect(nowOffset(5, -10, 900)).toBe(0)
  expect(nowOffset(0, 0, 0)).toBe(0)
})

it("defaults to the first vertical channel and caps the line count", () => {
  const stations: Station[] = [
    {
      id: { net: "TW", sta: "KMNB" },
      name: "",
      channels: [
        { loc: "", cha: "BHE" },
        { loc: "", cha: "BHN" },
      ],
    },
    {
      id: { net: "TW", sta: "NACB" },
      name: "Nanao",
      channels: [
        { loc: "", cha: "BHZ" },
        { loc: "", cha: "BHN" },
      ],
    },
  ]
  expect(defaultChannel(stations)).toEqual({
    net: "TW",
    sta: "NACB",
    loc: "",
    cha: "BHZ",
  })
  expect(defaultChannel([])).toBeNull()
  expect(lineCount(12, 15)).toBe(48)
  expect(lineCount(24, 5)).toBe(288)
  expect(lineCount(48, 5)).toBe(288)
})

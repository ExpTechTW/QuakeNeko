import { expect, it } from "vitest"

import { clockMs, sMinusP, unreadCount } from "./readout.ts"

const picks = [
  { nslc: "TW.NACB..BHZ", phase: "P", time: 100 },
  { nslc: "TW.NACB..BHN", phase: "S", time: 104.1 },
  { nslc: "TW.SSLB..BHZ", phase: "P", time: 101 },
]

it("S−P uses the station's picks on any component", () => {
  const result = sMinusP(picks, "TW.NACB..BHE")
  expect(result?.seconds).toBeCloseTo(4.1, 9)
  expect(result?.km).toBeCloseTo((4.1 * 6) / 0.73, 9)
  expect(Math.round(result?.km ?? 0)).toBe(34)
})

it("S−P needs both picks, S after P", () => {
  expect(sMinusP(picks, "TW.SSLB..BHZ")).toBeNull()
  expect(sMinusP(picks, null)).toBeNull()
  expect(
    sMinusP(
      [
        { nslc: "A.B..Z", phase: "P", time: 10 },
        { nslc: "A.B..Z", phase: "S", time: 9 },
      ],
      "A.B..Z"
    )
  ).toBeNull()
})

it("unread count never goes negative", () => {
  expect(unreadCount(5, 2)).toBe(3)
  expect(unreadCount(2, 5)).toBe(0)
})

it("clockMs shows milliseconds in the display zone", () => {
  // 2026-11-10 03:43:28.120 UTC
  const t = 1_794_282_208.12
  expect(clockMs(t, 0)).toBe("03:43:28.120")
  expect(clockMs(t, 8 * 3600)).toBe("11:43:28.120")
  expect(clockMs(-0.5, 0)).toBe("23:59:59.500")
  expect(clockMs(Number.NaN, 0)).toBe("—")
})

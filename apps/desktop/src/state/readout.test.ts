import { expect, it } from "vitest"

import { initialSession, MAX_PROBLEMS, reduceNotice } from "@/engine/session.ts"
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

it("the unread log count keeps counting past the kept problems", () => {
  const problem = (state: typeof initialSession, n: number) =>
    reduceNotice(state, { type: "problem", message: `p${n}` })
  let state = initialSession
  for (let n = 1; n <= MAX_PROBLEMS + 50; n += 1) {
    state = problem(state, n)
  }
  // Only the newest messages are kept; the counter has every one.
  expect(state.problems).toHaveLength(MAX_PROBLEMS)
  expect(state.problems.at(-1)).toBe(`p${MAX_PROBLEMS + 50}`)
  expect(state.problemCount).toBe(MAX_PROBLEMS + 50)

  // The log was opened: seen is the counter then. A new problem lights
  // the dot again, also past the cap.
  const seen = state.problemCount
  expect(unreadCount(state.problemCount, seen)).toBe(0)
  state = problem(state, MAX_PROBLEMS + 51)
  expect(state.problems).toHaveLength(MAX_PROBLEMS)
  expect(unreadCount(state.problemCount, seen)).toBe(1)
})

it("clockMs shows milliseconds in the display zone", () => {
  // 2026-11-10 03:43:28.120 UTC
  const t = 1_794_282_208.12
  expect(clockMs(t, 0)).toBe("03:43:28.120")
  expect(clockMs(t, 8 * 3600)).toBe("11:43:28.120")
  expect(clockMs(-0.5, 0)).toBe("23:59:59.500")
  expect(clockMs(Number.NaN, 0)).toBe("—")
})

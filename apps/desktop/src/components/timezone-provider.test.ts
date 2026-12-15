import { expect, it } from "vitest"

import { isTimeZone, offsetSeconds } from "./timezone-provider.tsx"

it("knows the two display zones and their offsets", () => {
  expect(offsetSeconds("taipei")).toBe(8 * 3600)
  expect(offsetSeconds("utc")).toBe(0)
  expect(isTimeZone("utc")).toBe(true)
  expect(isTimeZone("taipei")).toBe(true)
  expect(isTimeZone("mars")).toBe(false)
  expect(isTimeZone(null)).toBe(false)
})

import { expect, it } from "vitest"

import { LOCALES, localeKeys } from "./index.ts"

it("locales share one key set", () => {
  const [first, ...rest] = LOCALES
  const keys = localeKeys(first)
  expect(keys.length).toBeGreaterThan(60)
  for (const locale of rest) {
    expect(localeKeys(locale)).toEqual(keys)
  }
})

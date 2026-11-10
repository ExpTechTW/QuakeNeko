import { expect, it } from "vitest"

import {
  offsetSeconds,
  readTimeZone,
  writeTimeZone,
  type TimeZone,
} from "./timezone-provider.tsx"

function memory(): Pick<Storage, "getItem" | "setItem"> & {
  values: Map<string, string>
} {
  const values = new Map<string, string>()
  return {
    values,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => {
      values.set(key, value)
    },
  }
}

it("defaults to Taipei and keeps a stored zone", () => {
  const store = memory()
  expect(readTimeZone(store)).toBe("taipei")
  expect(readTimeZone(null)).toBe("taipei")
  expect(offsetSeconds("taipei")).toBe(8 * 3600)
  expect(offsetSeconds("utc")).toBe(0)

  writeTimeZone(store, "utc")
  expect(readTimeZone(store)).toBe("utc")
  writeTimeZone(store, "taipei")
  expect(readTimeZone(store)).toBe("taipei")

  store.setItem("timezone", "mars")
  expect(readTimeZone(store)).toBe("taipei")
  writeTimeZone(null, "utc" satisfies TimeZone)
})

it("ignores a throwing localStorage", () => {
  const broken: Pick<Storage, "getItem" | "setItem"> = {
    getItem() {
      throw new Error("denied")
    },
    setItem() {
      throw new Error("denied")
    },
  }
  expect(readTimeZone(broken)).toBe("taipei")
  expect(() => writeTimeZone(broken, "utc")).not.toThrow()
  expect(readTimeZone(broken)).toBe("taipei")
})

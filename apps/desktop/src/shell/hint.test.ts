import { expect, it } from "vitest"

import { readHintDismissed, writeHintDismissed } from "./hint.ts"

it("remembers a dismissed hint and ignores a broken store", () => {
  const pairs = new Map<string, string>()
  const storage = {
    getItem: (key: string) => pairs.get(key) ?? null,
    setItem: (key: string, value: string) => {
      pairs.set(key, value)
    },
  }
  expect(readHintDismissed(storage)).toBe(false)
  writeHintDismissed(storage)
  expect(readHintDismissed(storage)).toBe(true)
  const broken = {
    getItem: (): string | null => {
      throw new Error("blocked")
    },
    setItem: (): void => {
      throw new Error("blocked")
    },
  }
  expect(readHintDismissed(broken)).toBe(false)
  expect(() => writeHintDismissed(broken)).not.toThrow()
})

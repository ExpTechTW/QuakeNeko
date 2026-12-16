import { expect, it } from "vitest"

import { resolveTheme } from "./theme-provider.tsx"

it("resolves system to the OS theme and keeps a chosen one", () => {
  expect(resolveTheme("system", "dark")).toBe("dark")
  expect(resolveTheme("system", "light")).toBe("light")
  expect(resolveTheme("dark", "light")).toBe("dark")
  expect(resolveTheme("light", "dark")).toBe("light")
})

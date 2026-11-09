import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"

import { expect, it } from "vitest"

function sourceFiles(dir: string): string[] {
  const found: string[] = []
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) {
      found.push(...sourceFiles(path))
      continue
    }
    if (entry.name.endsWith(".test.ts") || entry.name.endsWith(".test.tsx")) {
      continue
    }
    if (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) {
      found.push(path)
    }
  }
  return found
}

it("uses performance.now and no other wall clock", () => {
  const offenders: string[] = []
  for (const path of sourceFiles("src")) {
    const text = readFileSync(path, "utf8")
    if (text.includes("Date.now") || text.includes("new Date")) {
      offenders.push(path)
    }
  }
  expect(offenders).toEqual([])
})

import { readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { expect, it } from "vitest"

import { LOCALES, localeKeys } from "./index.ts"

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))

function walkSourceFiles(dir: string, out: string[]) {
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, ent.name)
    if (ent.isDirectory()) {
      walkSourceFiles(full, out)
    } else if (
      /\.(ts|tsx)$/.test(ent.name) &&
      !ent.name.endsWith(".test.ts") &&
      !ent.name.endsWith(".test.tsx")
    ) {
      out.push(full)
    }
  }
}

it("locales share one key set", () => {
  const [first, ...rest] = LOCALES
  const keys = localeKeys(first)
  expect(keys.length).toBeGreaterThan(60)
  for (const locale of rest) {
    expect(localeKeys(locale)).toEqual(keys)
  }
})

it("every literal t(\"...\") key in src/ exists in locales", () => {
  const known = new Set(localeKeys(LOCALES[0]))
  const files: string[] = []
  walkSourceFiles(SRC_ROOT, files)
  const missing: string[] = []
  for (const file of files) {
    const src = readFileSync(file, "utf8")
    for (const m of src.matchAll(/\bt\(\s*"([a-zA-Z0-9_.-]+)"\s*\)/g)) {
      const key = m[1]
      if (key && !known.has(key)) {
        missing.push(`${file.slice(SRC_ROOT.length + 1)}: ${key}`)
      }
    }
  }
  expect(missing).toEqual([])
})

import { existsSync, readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"

import { expect, it } from "vitest"

/**
 * The page keeps its settings in the engine's store (docs/STATE.md 3.6).
 * Web storage holds one cache, `qn.boot.v1`, and nothing else. Every file
 * that touches `localStorage` or `sessionStorage`, and every storage key
 * in the source (a `qn.*` string literal), must be on this list.
 */
const ALLOWED: { path: string; keys: RegExp; why: string }[] = [
  {
    path: "src/state/config.ts",
    keys: /^qn\.boot\.v1$/,
    why:
      "the first-paint cache qn.boot.v1 (BOOT_CACHE_KEY): theme, locale, " +
      "timezone and the main window's layout before the engine's first " +
      "view. Until `general` is imported it hands its storage to the " +
      "legacy folder's readLegacyLook, which goes with that folder.",
  },
  {
    path: "src/state/legacy/",
    keys: /^qn\./,
    why:
      "the one-time import of the old keys into the store, which deletes " +
      "them once the engine has stored their section (C7), and the row " +
      "inference that writes qn.subscribed.v1 once. Remove this entry when " +
      "the folder is deleted, the release after P21.",
  },
  {
    path: "src/harness.tsx",
    keys: /^qn\.e2e\./,
    why:
      "the browser test harness only, never the app: the mock engine's " +
      "store survives a reload in sessionStorage (qn.e2e.keepStore, " +
      "qn.e2e.store; e2e/helpers-prefs.ts), and its `general` is imported " +
      "from localStorage as the page's own import would.",
  },
]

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

/** `text` without its comments, which may name storage freely. */
function code(text: string): string {
  return text
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/(^|[^:"'`\\])\/\/.*$/gm, "$1")
}

function allowance(path: string) {
  return ALLOWED.find((entry) =>
    entry.path.endsWith("/") ? path.startsWith(entry.path) : path === entry.path
  )
}

it("touches web storage only from the files on the allowlist", () => {
  const offenders: string[] = []
  for (const path of sourceFiles("src")) {
    const text = code(readFileSync(path, "utf8"))
    if (/\b(localStorage|sessionStorage)\b/.test(text) && !allowance(path)) {
      offenders.push(path)
    }
  }
  expect(offenders).toEqual([])
})

it("names only the allowed storage keys, each in its own file", () => {
  const offenders: string[] = []
  for (const path of sourceFiles("src")) {
    const text = code(readFileSync(path, "utf8"))
    for (const match of text.matchAll(/["'`](qn\.[\w.-]+)["'`]/g)) {
      const key = match[1] ?? ""
      if (!allowance(path)?.keys.test(key)) {
        offenders.push(`${path}: ${key}`)
      }
    }
  }
  expect(offenders).toEqual([])
})

it("lists only files and folders that exist", () => {
  for (const entry of ALLOWED) {
    expect(existsSync(entry.path), entry.path).toBe(true)
  }
})

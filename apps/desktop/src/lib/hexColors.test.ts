import { readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { parseSync } from "vite"
import { expect, it } from "vitest"

/**
 * Colours in components come from the page's tokens (`src/index.css`, the
 * Tailwind classes bound to them, `var(--token)`, or `src/lib/tokens.ts` for
 * canvas and map paint), never a `#rrggbb` / `#rgb` copy
 * (docs/UI_REDESIGN.md phase 9). This guard reads every `.tsx` under `src/`
 * as a syntax tree, so comments are free, and fails on a hex colour in any
 * string, template or JSX text outside the constants below.
 */

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))

/**
 * Constants whose hex colours are allowed: `{ file, constant, why }`, `file`
 * relative to `src/`. Keep it short: only colours that are not the page's
 * (a published scale, a convention), each in one named constant.
 */
const ALLOWED: { file: string; constant: string; why: string }[] = [
  {
    file: "shell/AnalysisWindow.tsx",
    constant: "INTENSITY_BADGE_STYLE",
    why: "CWA seismic intensity 0–7: the scale's published colours",
  },
  {
    file: "shell/AnalysisWindow.tsx",
    constant: "LPGM_BADGE_STYLE",
    why: "JMA long-period ground motion classes 0–4: the scale's published colours",
  },
  {
    file: "shell/AnalysisCharts.tsx",
    constant: "INTENSITY_BAND_COLORS_LIGHT",
    why: "the same CWA intensity scale as plot-band tints (light theme)",
  },
  {
    file: "shell/AnalysisCharts.tsx",
    constant: "COMPONENT_COLORS",
    why: "NS / EW / UD in the Okabe–Ito colour-blind-safe orange / bluish green / blue (no red)",
  },
]

const HEX = /#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{3})(?![0-9a-fA-F])/g

function tsxFiles(dir: string): string[] {
  const found: string[] = []
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) {
      found.push(...tsxFiles(path))
    } else if (entry.name.endsWith(".tsx")) {
      found.push(path)
    }
  }
  return found
}

interface Node {
  type: string
  start: number
  end: number
  [field: string]: unknown
}

function isNode(value: unknown): value is Node {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { type?: unknown }).type === "string"
  )
}

function visit(node: Node, fn: (node: Node) => void) {
  fn(node)
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) {
      for (const item of value) {
        if (isNode(item)) {
          visit(item, fn)
        }
      }
    } else if (isNode(value)) {
      visit(value, fn)
    }
  }
}

/** The text of a string, template piece or JSX text node; null for anything else. */
function textOf(node: Node): string | null {
  if (node.type === "Literal" && typeof node.value === "string") {
    return node.value
  }
  if (node.type === "TemplateElement") {
    const quasi = node.value as { cooked: string | null; raw: string }
    return quasi.cooked ?? quasi.raw
  }
  if (node.type === "JSXText" && typeof node.value === "string") {
    return node.value
  }
  return null
}

interface Scan {
  /** `file:line #hex` outside an allowed constant. */
  found: string[]
  /** `file constant` → how many hex colours it holds. */
  allowed: Map<string, number>
}

function scan(): Scan {
  const found: string[] = []
  const allowed = new Map<string, number>()
  for (const file of tsxFiles(SRC_ROOT)) {
    const rel = file.slice(SRC_ROOT.length + 1)
    const text = readFileSync(file, "utf8")
    const program = parseSync(file, text).program as unknown as Node
    const spans: { name: string; start: number; end: number }[] = []
    visit(program, (node) => {
      if (node.type !== "VariableDeclarator") {
        return
      }
      const id = node.id as { name?: unknown } | undefined
      const name = typeof id?.name === "string" ? id.name : ""
      if (ALLOWED.some((item) => item.file === rel && item.constant === name)) {
        spans.push({ name, start: node.start, end: node.end })
      }
    })
    visit(program, (node) => {
      const value = textOf(node)
      if (value === null) {
        return
      }
      for (const match of value.matchAll(HEX)) {
        const span = spans.find(
          (item) => node.start >= item.start && node.end <= item.end
        )
        if (span) {
          const key = `${rel} ${span.name}`
          allowed.set(key, (allowed.get(key) ?? 0) + 1)
        } else {
          const line = text.slice(0, node.start).split("\n").length
          found.push(`${rel}:${line} ${match[0]}`)
        }
      }
    })
  }
  return { found, allowed }
}

const result = scan()

it("no hard-coded hex colours in components outside the allow-list", () => {
  expect(result.found).toEqual([])
})

it("every allow-list entry still holds hex colours", () => {
  const stale = ALLOWED.filter(
    (item) => !result.allowed.has(`${item.file} ${item.constant}`)
  ).map((item) => `${item.file} ${item.constant}`)
  expect(stale).toEqual([])
})

it("finds a hex colour in a class name, a style and a template", () => {
  const sample = [
    'const a = <span className="text-[#4ade80]" />',
    'const b = <span style={{ color: "#fff" }} />',
    "const c = `border-[#22c55e]/40`",
    'const d = "#1 of 3 · #12"',
  ].join("\n")
  const program = parseSync("sample.tsx", sample).program as unknown as Node
  const hits: string[] = []
  visit(program, (node) => {
    const value = textOf(node)
    for (const match of value?.matchAll(HEX) ?? []) {
      hits.push(match[0])
    }
  })
  expect(hits).toEqual(["#4ade80", "#fff", "#22c55e"])
})

import { existsSync, readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { parseSync } from "vite"
import { describe, expect, it } from "vitest"

import { UI_FONT_FALLBACK_PX, UI_FONT_VARIABLE } from "./uiFont.ts"

/**
 * Type and keyboard guards (docs/UI_REDESIGN.md phase 9). Every page source
 * under `src/` (tests excluded) is read as a syntax tree, so comments are
 * free:
 *
 * - text is sized by the semantic classes (`text-ui-lg`, `text-ui`,
 *   `text-ui-sm`, `text-micro`), never `text-[Npx]`;
 * - canvas fonts and inline font sizes read the same variables
 *   (`src/lib/uiFont.ts`), never a pixel literal;
 * - a raw `<button>` says its `tabIndex`: WebKit skips a plain button on
 *   Tab, so `tabIndex={0}` makes it a stop there too (`-1` for one that has
 *   no keyboard action). The shared `Button` sets 0 itself.
 */

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))

/**
 * Files phase 9b1 converts together with the density work (`/` ends a
 * folder). Both guards skip them until then. Emptied after the 9b1 merge.
 */
const PENDING_9B1 = [
  "components/ui/",
  "index.css",
  "wave/WaveToolbar.tsx",
  "wave/toolbarGroups.tsx",
  "wave/useToolbarFit.ts",
  "wave/stageGeometry.ts",
  "wave/rows.ts",
  "wave/RowLabel.tsx",
  "shell/LeftPanel.tsx",
  "panes/RightColumn.tsx",
  "shell/EventsTab.tsx",
  "shell/ChannelsTab.tsx",
  "shell/DisplaySettings.tsx",
  "shell/AppShell.tsx",
  "shell/TopBar.tsx",
  // The root and the theme provider (where the root element gets its theme).
  "main.tsx",
  "components/theme-provider.tsx",
]

/**
 * Pixel sizes kept on purpose: headline figures, larger than any UI size,
 * `{ file, size, why }`. A new one needs a reason here.
 */
const FIGURES: { file: string; size: string; why: string }[] = [
  {
    file: "shell/AnalysisWindow.tsx",
    size: "text-[15px]",
    why: "a summary card's value and the out-of-range heading: figures",
  },
  {
    file: "shell/AnalysisWindow.tsx",
    size: "text-[17px]",
    why: "the intensity badge's class, a figure in a 44 px tile",
  },
  {
    file: "panes/EventSummaryCard.tsx",
    size: "text-[15px]",
    why: "the event's magnitude, the card's headline figure",
  },
  {
    file: "event/LocateSection.tsx",
    size: "text-[18px]",
    why: "the magnitude value, the section's headline figure",
  },
]

/**
 * Files whose canvas or inline font sizes stay in pixels: `{ file, why }`.
 * Keep it short: only text that is not the page's UI.
 */
const FIXED_FONTS: { file: string; why: string }[] = [
  {
    file: "shell/analysisShareImage.ts",
    why: "the share image: drawn off-screen at a fixed size, the same picture in every density",
  },
  {
    file: "map/style.ts",
    why: "basemap labels: MapLibre layer sizes per zoom from the GSI style, cartography and not UI text",
  },
]

function pending(rel: string): boolean {
  return PENDING_9B1.some((entry) =>
    entry.endsWith("/") ? rel.startsWith(entry) : rel === entry
  )
}

function sourceFiles(dir: string): string[] {
  const found: string[] = []
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) {
      found.push(...sourceFiles(path))
    } else if (
      /\.tsx?$/.test(entry.name) &&
      !/\.test\.tsx?$/.test(entry.name)
    ) {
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

/** An identifier's, string key's or JSX attribute's name. */
function nameOf(node: unknown): string {
  if (!isNode(node)) {
    return ""
  }
  if (typeof node.name === "string") {
    return node.name
  }
  if (node.type === "Literal" && typeof node.value === "string") {
    return node.value
  }
  return ""
}

const PX_CLASS = /text-\[\d+(?:\.\d+)?px\]/g
/** A pixel literal in source text: `10px`, `9.5px`, or `${size}px`. */
const PX_TEXT = /\d(?:\.\d+)?px\b|\}px\b/

interface Scan {
  /** `file:line text-[Npx]` outside the allow-lists. */
  classes: string[]
  /** `file text-[Npx]` → count, for the figures allowed. */
  figures: Map<string, number>
  /** `file:line what` for a canvas font or inline size in pixels. */
  fonts: string[]
  /** Files of `FIXED_FONTS` that still hold one. */
  fixed: Set<string>
  /** `file:line` of a raw `<button>` without `tabIndex`. */
  buttons: string[]
}

function scanSource(rel: string, text: string, into: Scan) {
  const program = parseSync(`${rel}`, text).program as unknown as Node
  const line = (node: Node) => text.slice(0, node.start).split("\n").length
  const skip = pending(rel)
  const fixedFile = FIXED_FONTS.some((item) => item.file === rel)
  const fontHit = (node: Node, what: string) => {
    if (skip) {
      return
    }
    if (fixedFile) {
      into.fixed.add(rel)
    } else {
      into.fonts.push(`${rel}:${line(node)} ${what}`)
    }
  }
  visit(program, (node) => {
    const value = textOf(node)
    if (value !== null && !skip) {
      for (const match of value.matchAll(PX_CLASS)) {
        if (FIGURES.some((f) => f.file === rel && f.size === match[0])) {
          const key = `${rel} ${match[0]}`
          into.figures.set(key, (into.figures.get(key) ?? 0) + 1)
        } else {
          into.classes.push(`${rel}:${line(node)} ${match[0]}`)
        }
      }
    }
    // `ctx.font = "10px …"`, `el.style.fontSize = "10px"`.
    if (node.type === "AssignmentExpression") {
      const left = node.left as Node
      const right = node.right as Node
      const prop = left.type === "MemberExpression" ? nameOf(left.property) : ""
      if (
        (prop === "font" || prop === "fontSize") &&
        PX_TEXT.test(text.slice(right.start, right.end))
      ) {
        fontHit(node, prop)
      }
    }
    // `style={{ fontSize: 10 }}`, `{ fontSize: "10px" }`, MapLibre `"text-size": 11`.
    if (node.type === "Property") {
      const key = nameOf(node.key)
      const valueNode = node.value as Node
      const source = text.slice(valueNode.start, valueNode.end)
      if (
        (key === "fontSize" || key === "font-size" || key === "text-size") &&
        /\d/.test(source)
      ) {
        fontHit(node, key)
      }
    }
    // SVG `<text fontSize={10}>`.
    if (node.type === "JSXAttribute" && nameOf(node.name) === "fontSize") {
      fontHit(node, "fontSize")
    }
    if (
      node.type === "JSXOpeningElement" &&
      nameOf(node.name) === "button" &&
      !skip
    ) {
      const attributes = node.attributes as Node[]
      const hasTabIndex = attributes.some(
        (attr) =>
          attr.type === "JSXAttribute" && nameOf(attr.name) === "tabIndex"
      )
      if (!hasTabIndex) {
        into.buttons.push(`${rel}:${line(node)}`)
      }
    }
  })
}

function scan(): Scan {
  const result: Scan = {
    classes: [],
    figures: new Map(),
    fonts: [],
    fixed: new Set(),
    buttons: [],
  }
  for (const file of sourceFiles(SRC_ROOT)) {
    const rel = file.slice(SRC_ROOT.length + 1)
    scanSource(rel, readFileSync(file, "utf8"), result)
  }
  return result
}

const result = scan()

function sample(source: string, rel = "sample.tsx"): Scan {
  const into: Scan = {
    classes: [],
    figures: new Map(),
    fonts: [],
    fixed: new Set(),
    buttons: [],
  }
  scanSource(rel, source, into)
  return into
}

describe("type sizes", () => {
  it("no text-[Npx] class outside the allow-lists", () => {
    expect(result.classes).toEqual([])
  })

  it("every figure on the allow-list is still used, and larger than any UI size", () => {
    const stale = FIGURES.filter(
      (item) => !result.figures.has(`${item.file} ${item.size}`)
    ).map((item) => `${item.file} ${item.size}`)
    expect(stale).toEqual([])
    const largest = Math.max(...Object.values(UI_FONT_FALLBACK_PX))
    for (const item of FIGURES) {
      expect(Number.parseFloat(item.size.slice(6)), item.size).toBeGreaterThan(
        largest
      )
    }
  })

  it("no canvas font or inline font size in pixels outside the allow-list", () => {
    expect(result.fonts).toEqual([])
  })

  it("every fixed-font file on the allow-list still holds one", () => {
    const stale = FIXED_FONTS.filter(
      (item) => !result.fixed.has(item.file)
    ).map((item) => item.file)
    expect(stale).toEqual([])
  })

  it("the fallback sizes are the stylesheet's compact ones", () => {
    const css = readFileSync(join(SRC_ROOT, "index.css"), "utf8")
    for (const [size, variable] of Object.entries(UI_FONT_VARIABLE)) {
      const match = new RegExp(`${variable}:\\s*([\\d.]+)px`).exec(css)
      expect(match?.[1], variable).toBe(
        String(UI_FONT_FALLBACK_PX[size as keyof typeof UI_FONT_VARIABLE])
      )
    }
  })

  it("finds pixel sizes in a class, a canvas font, a template and a style", () => {
    const found = sample(
      [
        'const a = <span className="md:text-[11px] text-[9.5px]" />',
        'const b = cn("text-ui", "text-[13px]")',
        'ctx.font = "600 10px system-ui"',
        "ctx.font = `${weight} ${size}px ${MONO}`",
        'el.style.fontSize = "11px"',
        "const c = <span style={{ fontSize: 10 }} />",
        "const d = <text fontSize={9} />",
        'ctx.font = canvasFont("micro", MONO)',
        'el.style.fontSize = uiFontVar("sm")',
        "// text-[12px] in a comment is free",
      ].join("\n")
    )
    expect(found.classes).toEqual([
      "sample.tsx:1 text-[11px]",
      "sample.tsx:1 text-[9.5px]",
      "sample.tsx:2 text-[13px]",
    ])
    expect(found.fonts).toEqual([
      "sample.tsx:3 font",
      "sample.tsx:4 font",
      "sample.tsx:5 fontSize",
      "sample.tsx:6 fontSize",
      "sample.tsx:7 fontSize",
    ])
  })
})

describe("Tab stops", () => {
  it("every raw <button> has a tabIndex", () => {
    expect(result.buttons).toEqual([])
  })

  it("finds a button without tabIndex, not one with it or the shared Button", () => {
    const found = sample(
      [
        'const a = <button type="button" onClick={go}>A</button>',
        'const b = <button type="button" tabIndex={0}>B</button>',
        "const c = <Button onClick={go}>C</Button>",
        "const d = <button {...props} />",
      ].join("\n")
    )
    expect(found.buttons).toEqual(["sample.tsx:1", "sample.tsx:4"])
  })
})

it("every PENDING_9B1 entry names a file or folder that exists", () => {
  const missing = PENDING_9B1.filter(
    (entry) => !existsSync(join(SRC_ROOT, entry))
  )
  expect(missing).toEqual([])
})

it("the pending files are skipped by both guards", () => {
  const found = sample(
    '<button className="text-[9px]" style={{ fontSize: 9 }} />',
    "wave/RowLabel.tsx"
  )
  expect(found.classes).toEqual([])
  expect(found.fonts).toEqual([])
  expect(found.buttons).toEqual([])
})

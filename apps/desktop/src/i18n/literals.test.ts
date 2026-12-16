import { readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { parseSync } from "vite"
import { expect, it } from "vitest"

/**
 * User-visible text lives in `src/i18n/locales/*.json` (docs/UI_REDESIGN.md
 * phase 8). This guard reads every page source (tests excluded) as a syntax
 * tree, so comments are free, and fails on:
 *
 * - CJK text (Han, kana, Hangul, CJK and full-width punctuation) in any
 *   string, template or JSX text;
 * - English words in JSX text and in the string value of a UI attribute
 *   (`title`, `placeholder`, `aria-label`, `label`, …). A word is English
 *   when it has two lowercase letters in a row: codes such as NSLC, QC,
 *   PGA, Hz, dB, Mw and P / S pass.
 *
 * Text meant only for developers (console, `reportToEngine`) is not JSX and
 * passes. Strings built outside JSX (canvas text, object fields) are only
 * checked for CJK.
 */

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))

const CJK =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}　-〿＀-￯]/u

/**
 * CJK text allowed outside the locale files: `{ file, text, why }`, with
 * `file` relative to `src/`. Empty: add an entry only for data the page
 * matches against (never text it shows), and say why.
 */
const ALLOWED_CJK: { file: string; text: string; why: string }[] = []

/** Words allowed in JSX text and UI attributes. Keep it short. */
const ALLOWED_WORDS = new Set([
  // The product name.
  "QuakeNeko",
  // A protocol name, as in the SeedLink / FDSN switches.
  "SeedLink",
  // Unit symbols.
  "km",
  "cm",
  "gal",
  // LPGM absolute velocity response, a quantity symbol (1.6–7.8 s Sva).
  "Sva",
])

/** JSX attributes whose string value is shown to the user. */
const UI_ATTRIBUTES = new Set([
  "title",
  "placeholder",
  "aria-label",
  "aria-description",
  "aria-roledescription",
  "alt",
  "label",
  "sub",
  "subtitle",
  "k",
  "xLabel",
  "yLabel",
  "unit",
  "hint",
  "heading",
  "caption",
  "description",
  "tooltip",
])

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
  [field: string]: unknown
}

function isNode(value: unknown): value is Node {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { type?: unknown }).type === "string"
  )
}

function visit(
  node: Node,
  parent: Node | null,
  fn: (node: Node, parent: Node | null) => void
) {
  fn(node, parent)
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) {
      for (const item of value) {
        if (isNode(item)) {
          visit(item, node, fn)
        }
      }
    } else if (isNode(value)) {
      visit(value, node, fn)
    }
  }
}

/** The English words of `text` not on the allow-list. */
function englishWords(text: string): string[] {
  return (text.match(/[A-Za-z][A-Za-z0-9]*/g) ?? []).filter(
    (word) => /[a-z]{2}/.test(word) && !ALLOWED_WORDS.has(word)
  )
}

function attributeName(node: Node): string {
  const name = node.name as Node & { name?: unknown; namespace?: Node }
  return typeof name.name === "string" ? name.name : ""
}

interface Finding {
  where: string
  text: string
}

function findings(): { cjk: Finding[]; english: Finding[] } {
  const cjk: Finding[] = []
  const english: Finding[] = []
  for (const file of sourceFiles(SRC_ROOT)) {
    const rel = file.slice(SRC_ROOT.length + 1)
    const text = readFileSync(file, "utf8")
    const where = (node: Node) =>
      `${rel}:${text.slice(0, node.start).split("\n").length}`
    const program = parseSync(file, text).program as unknown as Node
    visit(program, null, (node, parent) => {
      let value: string | null = null
      if (node.type === "Literal" && typeof node.value === "string") {
        value = node.value
      } else if (node.type === "TemplateElement") {
        const quasi = node.value as { cooked: string | null; raw: string }
        value = quasi.cooked ?? quasi.raw
      } else if (node.type === "JSXText" && typeof node.value === "string") {
        value = node.value
      }
      if (value === null) {
        return
      }
      const shown = value.trim()
      if (
        CJK.test(shown) &&
        !ALLOWED_CJK.some((item) => item.file === rel && item.text === shown)
      ) {
        cjk.push({ where: where(node), text: shown })
      }
      const uiAttribute =
        node.type === "Literal" &&
        parent?.type === "JSXAttribute" &&
        UI_ATTRIBUTES.has(attributeName(parent)) &&
        !/^https?:\/\//.test(shown)
      if (
        (node.type === "JSXText" || uiAttribute) &&
        englishWords(shown).length > 0
      ) {
        english.push({ where: where(node), text: shown })
      }
    })
  }
  return { cjk, english }
}

const found = findings()

it("no CJK text outside the locale files", () => {
  expect(found.cjk).toEqual([])
})

it("no English words in JSX text or UI attributes", () => {
  expect(found.english).toEqual([])
})

it("the allow-lists only hold what is still needed", () => {
  const words = new Set<string>()
  for (const file of sourceFiles(SRC_ROOT)) {
    const text = readFileSync(file, "utf8")
    for (const word of ALLOWED_WORDS) {
      if (new RegExp(`\\b${word}\\b`).test(text)) {
        words.add(word)
      }
    }
  }
  expect([...ALLOWED_WORDS].filter((word) => !words.has(word))).toEqual([])
  for (const item of ALLOWED_CJK) {
    expect(readFileSync(join(SRC_ROOT, item.file), "utf8")).toContain(item.text)
  }
})

it("the guard's CJK and word rules", () => {
  expect(CJK.test("通道")).toBe(true)
  expect(CJK.test("：")).toBe(true)
  expect(CJK.test("ML 3.4 · P / S — NSLC")).toBe(false)
  expect(englishWords("Reload")).toEqual(["Reload"])
  expect(englishWords("NSLC · PGA (gal) · 5 Hz · Mw* · dB")).toEqual([])
  expect(englishWords("pre_filt")).toEqual(["pre", "filt"])
})

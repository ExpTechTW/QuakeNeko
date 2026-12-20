import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { describe, expect, it } from "vitest"

import { emptyEventView, type EventView } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import { MagnitudeCard } from "./MagnitudeSection.tsx"
import {
  MagnitudeWarning,
  MagnitudeWarningReasons,
} from "./MagnitudeWarning.tsx"

const tw = (key: string) => translate("zh-TW", key)
const en = (key: string) => translate("en", key)

const MISMATCH = {
  key: "event.mag_warning.moment_mismatch",
  args: { median: "6.68", diff: "0.38", count: "2" },
}
const FEW = { key: "event.mag_warning.few_stations", args: { n: "2" } }

/** The attributes of the first element in `html` that has `attr`. */
function tagWith(html: string, attr: string): string {
  const match = new RegExp(`<[a-z]+[^>]*\\s${attr}[^>]*>`).exec(html)
  return match?.[0] ?? ""
}

/** An attribute's value in a tag, unescaped. */
function attrOf(tag: string, name: string): string | null {
  const match = new RegExp(`\\s${name}="([^"]*)"`).exec(tag)
  return match
    ? (match[1] ?? "")
        .replaceAll("&quot;", '"')
        .replaceAll("&#x27;", "'")
        .replaceAll("&amp;", "&")
    : null
}

describe("MagnitudeWarning", () => {
  it("is a focusable ⚠ in the warning token, named by its reasons", () => {
    const html = renderToStaticMarkup(
      createElement(MagnitudeWarning, { warnings: [MISMATCH, FEW], t: tw })
    )
    const tag = tagWith(html, "data-magnitude-warning")
    expect(tag.startsWith("<button")).toBe(true)
    expect(attrOf(tag, "tabindex")).toBe("0")
    expect(attrOf(tag, "aria-label")).toBe(
      "可能不準確：與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）；測站數少：僅 2 站"
    )
    // The cell's or the row's own tooltip stays off the mark.
    expect(attrOf(tag, "title")).toBe("")
    expect(attrOf(tag, "class")).toContain("text-warn")
    expect(html).toContain("lucide-triangle-alert")
  })

  it("draws nothing without a reason", () => {
    for (const warnings of [[], undefined, null]) {
      expect(
        renderToStaticMarkup(
          createElement(MagnitudeWarning, { warnings, t: tw })
        )
      ).toBe("")
    }
  })

  it("inside a button, is a labelled image whose native tooltip lists the reasons", () => {
    const html = renderToStaticMarkup(
      createElement(MagnitudeWarning, {
        warnings: [MISMATCH, FEW],
        t: en,
        inButton: true,
      })
    )
    expect(html).not.toContain("<button")
    const tag = tagWith(html, "data-magnitude-warning")
    expect(attrOf(tag, "role")).toBe("img")
    expect(attrOf(tag, "aria-label")).toBe(
      "May be inaccurate: Differs by 0.38 from the median 6.68 of 2 other moment magnitudes; Few stations: 2"
    )
    expect(attrOf(tag, "title")).toBe(
      [
        "May be inaccurate",
        "Differs by 0.38 from the median 6.68 of 2 other moment magnitudes",
        "Few stations: 2",
      ].join("\n")
    )
    expect(attrOf(tag, "class")).toContain("text-warn")
  })

  it("its tooltip says what the mark means, then one line per reason", () => {
    const html = renderToStaticMarkup(
      createElement(MagnitudeWarningReasons, {
        lines: [
          "與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）",
          "測站數少：僅 2 站",
        ],
        t: tw,
      })
    )
    expect(html).toContain("可能不準確")
    expect(
      [
        ...html.matchAll(/data-magnitude-warning-reason="true"[^>]*>([^<]*)</g),
      ].map((m) => m[1])
    ).toEqual([
      "與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）",
      "測站數少：僅 2 站",
    ])
    expect(html).toContain('data-status-icon="warn"')
  })
})

describe("the magnitude table's warnings", () => {
  type Row = EventView["magnitudes"][number]
  const row = (extra: Partial<Row>): Row => ({
    mag_type: "Mw",
    value: 6.58,
    uncertainty: 0.1,
    n_used: 9,
    lower_bound: false,
    out_of_region: false,
    bound_reason: null,
    ...extra,
  })
  const card = (magnitudes: Row[]) =>
    renderToStaticMarkup(
      createElement(MagnitudeCard, {
        event: emptyEventView({ magnitudes }),
        t: tw,
      })
    )
  /** The value cell of a scale's row. */
  const cell = (html: string, type: string) => {
    const tr = new RegExp(`<tr[^>]*data-magnitude="${type}"[^>]*>(.*?)</tr>`)
    const cells = [
      ...(tr.exec(html)?.[1] ?? "").matchAll(/<td[^>]*>.*?<\/td>/g),
    ]
    return cells[1]?.[0] ?? ""
  }

  it("puts ⚠ before a flagged value, ≥ too for a lower bound, and the note under the table", () => {
    const html = card([
      row({
        lower_bound: true,
        bound_reason: "stress_drop_implausible",
        warnings: [MISMATCH],
      }),
      row({ mag_type: "ML", value: 6.41 }),
    ])
    const mw = cell(html, "Mw")
    expect(attrOf(tagWith(mw, "data-warning"), "data-warning")).toBe("true")
    expect(attrOf(tagWith(mw, "data-lower-bound"), "data-lower-bound")).toBe(
      "true"
    )
    // The ⚠, then the value: the numbers stay aligned.
    expect(mw).toMatch(/data-magnitude-warning[^>]*>.*<\/button>≥6\.58<\/td>/)
    expect(attrOf(tagWith(mw, "data-magnitude-warning"), "aria-label")).toBe(
      "可能不準確：與其他矩規模中位數 6.68 相差 0.38（2 個矩規模）"
    )
    // The cell's own tooltip still says why it is a lower bound.
    expect(attrOf(tagWith(mw, "data-lower-bound"), "title")).toBe(
      tw("event.mag_bound_stress_drop_implausible")
    )
    const ml = cell(html, "ML")
    expect(ml).not.toContain("data-magnitude-warning")
    expect(ml).not.toContain("data-warning")
    // One mark in the table: the flagged value's.
    expect(html.match(/data-magnitude-warning="true"/g)).toHaveLength(1)
    // Both notes: ≥ and ⚠.
    expect(html).toContain('data-magnitude-note="lower-bound"')
    const note = /<p[^>]*data-magnitude-note="warning"[^>]*>(.*?)<\/p>/.exec(
      html
    )?.[1]
    expect(note).toContain('data-status-icon="warn"')
    expect(note).toContain("可能不準確，滑過看原因")
    // The table's rows: no extra element counts as a scale.
    expect(html.match(/data-magnitude="/g)).toHaveLength(2)
  })

  it("has no mark or note when no value shown is flagged", () => {
    const plain = card([row({}), row({ mag_type: "ML", value: 6.41 })])
    expect(plain).not.toContain("data-magnitude-warning")
    expect(plain).not.toContain('data-magnitude-note="warning"')
    // A flagged scale the table could not compute shows no value, no mark.
    const missing = card([row({ value: null, warnings: [FEW] })])
    expect(missing).not.toContain("data-magnitude-warning")
    expect(missing).not.toContain('data-magnitude-note="warning"')
  })
})

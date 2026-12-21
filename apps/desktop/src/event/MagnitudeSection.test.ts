import { createElement } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { describe, expect, it } from "vitest"

import {
  emptyEventView,
  type CmtView,
  type EventView,
  type WphaseView,
} from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import { FocalMechanismCard, MagnitudeCard } from "./MagnitudeSection.tsx"

const tw = (key: string) => translate("zh-TW", key)

type Row = EventView["magnitudes"][number]
type Origin = NonNullable<EventView["origin"]>

const ORIGIN: Origin = {
  time: 1460737086,
  lat: 32.75,
  lon: 130.76,
  depth_km: 12,
  depth_fixed: false,
  depth_source: "free",
  rms: 0.3,
  erh_km: 2,
  erz_km: 3,
  gap_deg: 90,
  dmin_km: 10,
  quality: "B",
  quality_fit: "A",
  quality_geometry: "B",
  n_stations: 20,
  n_p: 20,
  n_s: 10,
  velocity_model: "iasp91",
  unreliable: false,
  arrivals: [],
}

function row(extra: Partial<Row>): Row {
  return {
    mag_type: "Mww",
    value: 6.76,
    uncertainty: 0.05,
    n_used: 25,
    lower_bound: false,
    out_of_region: false,
    bound_reason: null,
    ...extra,
  }
}

/** A vertical strike-slip solution. */
function solution(extra: Partial<CmtView> = {}): CmtView {
  return {
    lat: 32.75,
    lon: 130.76,
    depth_km: 12,
    shift_s: 9.5,
    mt: [0, 0, 0, 1, 0, 0],
    m0: 1.8e19,
    mw: 6.76,
    dc: 0.93,
    plane1: { strike: 226, dip: 84, rake: -142 },
    plane2: { strike: 131, dip: 52, rake: -8 },
    vr: 0.88,
    n_sta: 25,
    n_comp: 25,
    gap_deg: 60,
    band_lo: 0.001,
    band_hi: 0.005,
    quality: "A",
    ...extra,
  }
}

function wphase(extra: Partial<WphaseView> = {}): WphaseView {
  return { ...solution(), misfit: 0.31, ...extra }
}

/** The text of `html` without its tags. */
function text(html: string): string {
  return html.replace(/<[^>]*>/g, "")
}

/** The cells of a scale's row, as text. */
function cells(html: string, attr: string, type: string): string[] {
  const tr = new RegExp(`<tr[^>]*${attr}="${type}"[^>]*>(.*?)</tr>`)
  return [...(tr.exec(html)?.[1] ?? "").matchAll(/<td[^>]*>(.*?)<\/td>/g)].map(
    (m) => text(m[1] ?? "")
  )
}

describe("the Mww row", () => {
  const card = (extra: Partial<EventView>, offsetSeconds = 0) =>
    renderToStaticMarkup(
      createElement(MagnitudeCard, {
        event: emptyEventView({ origin: ORIGIN, ...extra }),
        t: tw,
        offsetSeconds,
      })
    )

  it("has the value and the stations, before Mwp, preferred when the engine says so", () => {
    const html = card({
      magnitudes: [
        row({ mag_type: "Mw*", value: 6.3, n_used: 4 }),
        row({ preferred: true }),
        row({ mag_type: "Mwp", value: 6.9, n_used: 30 }),
      ],
    })
    expect(cells(html, "data-magnitude", "Mww")).toEqual([
      "Mww",
      "6.76",
      "0.05",
      "25",
    ])
    const order = [...html.matchAll(/data-magnitude(?:-missing)?="([^"]+)"/g)]
      .map((m) => m[1])
      .filter((type) => type === "Mww" || type === "Mwp")
    expect(order).toEqual(["Mww", "Mwp"])
    const tr = /<tr[^>]*data-magnitude="Mww"[^>]*>/.exec(html)?.[0] ?? ""
    expect(tr).toContain("font-semibold")
    expect(tr).toContain(
      `title="${tw("event.mag_mww_note").replaceAll("&", "&amp;")}"`
    )
  })

  it("says why it is missing, the data's time in the display zone", () => {
    const html = card(
      {
        magnitudes: [row({ mag_type: "ML", value: 6.5, n_used: 40 })],
        magnitude_diagnostics: [
          {
            mag_type: "Mww",
            reason: "record_too_short",
            detail: "1460739500",
            n_valid: 0,
            min_stations: 5,
          },
        ],
      },
      9 * 3600
    )
    expect(cells(html, "data-magnitude-missing", "Mww")).toEqual([
      "Mww",
      "資料到 01:58:20 才足夠",
    ])
  })
})

describe("the focal mechanism card", () => {
  const card = (extra: Partial<EventView>) =>
    renderToStaticMarkup(
      createElement(FocalMechanismCard, {
        event: emptyEventView({ origin: ORIGIN, ...extra }),
        t: tw,
      })
    )

  it("shows the W-phase solution, labelled W 相位, when there is no CMT", () => {
    const html = card({ cmt: null, wphase: wphase() })
    expect(html).toContain("data-wphase-card")
    expect(html).not.toContain("data-cmt-card")
    expect(html).not.toContain("data-cmt-empty")
    const body = text(html)
    expect(body).toContain("Mww 6.76")
    expect(
      text(/<span[^>]*data-wphase-label[^>]*>.*?<\/span>/.exec(html)?.[0] ?? "")
    ).toBe("W 相位")
    expect(
      text(/<div[^>]*data-wphase-misfit[^>]*>.*?<\/div>/.exec(html)?.[0] ?? "")
    ).toBe("誤差 0.31 · DC 93%")
    expect(body).toContain("NP1 226° / 84° / -142°")
    expect(body).toContain("NP2 131° / 52° / -8°")
    expect(body).toContain("25 站數")
    expect(body).toContain("1–5 mHz")
    expect(body).toContain("形心深度 12 km · +9.5 s")
    // The beachball is labelled by its first plane.
    expect(html).toMatch(/aria-label="[^"]*226[^"]*84[^"]*-142[^"]*"/)
  })

  it("keeps the CMT first and lists the W-phase solution under it", () => {
    const html = card({
      cmt: solution({ mw: 6.3, n_sta: 4 }),
      wphase: wphase(),
    })
    const cmt = html.indexOf("data-cmt-card")
    const w = html.indexOf("data-wphase-card")
    expect(cmt).toBeGreaterThan(-1)
    expect(w).toBeGreaterThan(cmt)
    expect(text(html)).toContain("Mw* 6.30")
    expect(text(html)).toContain("Mww 6.76")
    expect(html).not.toContain("data-cmt-empty")
  })

  it("says why there is none when neither exists, and shows no misfit without one", () => {
    const empty = card({ cmt: null, wphase: null })
    expect(empty).toContain("data-cmt-empty")
    expect(empty).not.toContain("data-wphase-card")
    const unknown = card({ wphase: wphase({ misfit: null }) })
    expect(
      text(
        /<div[^>]*data-wphase-misfit[^>]*>.*?<\/div>/.exec(unknown)?.[0] ?? ""
      )
    ).toBe("誤差 — · DC 93%")
  })
})

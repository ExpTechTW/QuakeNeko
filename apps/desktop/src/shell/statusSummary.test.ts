import { expect, it } from "vitest"

import { emptyEventView, type EventView } from "@/engine/client.ts"
import { translate } from "@/i18n/index.ts"
import { statusEventSummary } from "./statusSummary.ts"

const tw = (key: string) => translate("zh-TW", key)

type Origin = NonNullable<EventView["origin"]>

function origin(extra: Partial<Origin> = {}): Origin {
  return {
    time: 1000,
    lat: 23.952,
    lon: 121.604,
    depth_km: 14.6,
    depth_fixed: false,
    depth_source: "free",
    rms: 0.14,
    erh_km: 1.8,
    erz_km: 2.6,
    gap_deg: 142,
    dmin_km: 12,
    quality: "B",
    quality_fit: "A",
    quality_geometry: "B",
    n_stations: 2,
    n_p: 2,
    n_s: 1,
    velocity_model: "taiwan_h14_1d",
    unreliable: false,
    arrivals: [],
    ...extra,
  }
}

const FEW = { key: "event.mag_warning.few_stations", args: { n: "2" } }

it("writes magnitude · origin · quality, or an em dash", () => {
  expect(statusEventSummary(null, tw)).toEqual({
    magnitude: null,
    warnings: [],
    rest: "",
    text: "—",
  })
  expect(statusEventSummary(emptyEventView(), tw).text).toBe("—")
  expect(
    statusEventSummary(emptyEventView({ origin: origin() }), tw)
  ).toMatchObject({
    magnitude: null,
    rest: "23.95°N 121.60°E 14.6 km · B",
    text: "23.95°N 121.60°E 14.6 km · B",
  })
  const located = statusEventSummary(
    emptyEventView({
      origin: origin({ quality: "" }),
      magnitudes: [
        { mag_type: "ML", value: 4.62, uncertainty: 0.1, n_used: 6 },
      ],
    }),
    tw
  )
  expect(located).toEqual({
    magnitude: "ML 4.6",
    warnings: [],
    rest: "23.95°N 121.60°E 14.6 km",
    text: "ML 4.6 · 23.95°N 121.60°E 14.6 km",
  })
  // South and west as such, not as negative north and east.
  expect(
    statusEventSummary(
      emptyEventView({ origin: origin({ lat: -23.5, lon: -70.04 }) }),
      tw
    ).rest
  ).toBe("23.50°S 70.04°W 14.6 km · B")
  // A magnitude alone.
  expect(
    statusEventSummary(
      emptyEventView({
        magnitudes: [
          { mag_type: "ML", value: 4.62, uncertainty: 0.1, n_used: 6 },
        ],
      }),
      tw
    )
  ).toMatchObject({ magnitude: "ML 4.6", rest: "", text: "ML 4.6" })
})

it("carries the headline's warnings, a lower bound's too", () => {
  const summary = statusEventSummary(
    emptyEventView({
      origin: origin(),
      magnitudes: [
        {
          mag_type: "Mw",
          value: 6.58,
          uncertainty: null,
          n_used: 2,
          lower_bound: true,
          bound_reason: "stress_drop_implausible",
          warnings: [FEW],
          preferred: true,
        },
        {
          mag_type: "Mpd",
          value: 6.2,
          uncertainty: null,
          n_used: 2,
          warnings: [
            {
              key: "event.mag_warning.scatter",
              args: { sigma: "0.6", n: "3" },
            },
          ],
          preferred: false,
        },
      ],
    }),
    tw
  )
  expect(summary).toEqual({
    magnitude: "Mw ≥6.6",
    warnings: [FEW],
    rest: "23.95°N 121.60°E 14.6 km · B",
    text: "Mw ≥6.6 · 23.95°N 121.60°E 14.6 km · B",
  })
})

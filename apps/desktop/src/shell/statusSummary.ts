import type { EventView, MessageView } from "@/engine/client.ts"
import { depthText, fixed, preferredMagnitude } from "@/event/format.ts"
import { magnitudeWarnings, NO_WARNINGS } from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import { magnitudeLabel } from "@/monitor/format.ts"

type Translate = (key: string) => string

const DASH = "—"
const SEP = " · "

/** The status bar's event summary: `ML 4.6 · 23.95N 121.60E 14.6 km · B`. */
export interface StatusEventSummary {
  /** `ML 4.6` (`Mw ≥6.6` for a lower bound), or null without one. */
  magnitude: string | null
  /** Why the magnitude may be inaccurate (the engine's); empty when none. */
  warnings: MessageView[]
  /** What follows the magnitude: the origin and its quality; empty without an origin. */
  rest: string
  /** The whole line, or an em dash without an origin or a magnitude. */
  text: string
}

/**
 * The open event in the status bar: the engine's headline magnitude, its
 * warnings, the epicentre and depth, the quality.
 */
export function statusEventSummary(
  event: Pick<EventView, "origin" | "magnitudes"> | null,
  t: Translate
): StatusEventSummary {
  const origin = event?.origin ?? null
  const preferred = preferredMagnitude(event?.magnitudes ?? [])
  const magnitude = preferred
    ? magnitudeLabel(
        preferred.value,
        preferred.mag_type,
        preferred.lower_bound === true
      )
    : null
  const rest: string[] = []
  if (origin) {
    rest.push(
      fill(t("status.origin"), {
        lat: fixed(origin.lat, 2),
        lon: fixed(origin.lon, 2),
        depth: depthText(
          origin.depth_km,
          origin.depth_fixed,
          origin.depth_source,
          1,
          t
        ),
      })
    )
    if (origin.quality) {
      rest.push(origin.quality)
    }
  }
  const parts = magnitude === null ? rest : [magnitude, ...rest]
  return {
    magnitude,
    warnings: preferred ? magnitudeWarnings(preferred) : NO_WARNINGS,
    rest: rest.join(SEP),
    text: parts.length > 0 ? parts.join(SEP) : DASH,
  }
}

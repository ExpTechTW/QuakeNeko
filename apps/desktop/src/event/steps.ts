import type { EventView, MessageView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { fixed, parseNslc, preferredMagnitude, qualityText } from "./format.ts"

export type StepId = "pick" | "locate" | "magnitude"

/** Empty until the step has its result, spinning while that step's job runs, then filled. */
export type StepDot = "empty" | "run" | "done"

const ORDER: StepId[] = ["pick", "locate", "magnitude"]

const DASH = "\u2014"

export function stationCount(picks: { nslc: string }[]): number {
  const stations = new Set(
    picks.map((pick) => {
      const nslc = parseNslc(pick.nslc)
      return nslc ? `${nslc.net}.${nslc.sta}` : pick.nslc
    })
  )
  return stations.size
}

/** Which step is running. Only `event.pending` decides; the stage text stays in the job bar. */
export function runningStep(pending: string | null): StepId | null {
  if (pending === "loading" || pending === "picking") {
    return "pick"
  }
  if (pending === "locating") {
    return "locate"
  }
  if (pending === "magnitudes") {
    return "magnitude"
  }
  return null
}

export function stepDots(event: {
  picks: readonly unknown[]
  origin: unknown
  magnitudes: readonly unknown[]
  pending: string | null
}): Record<StepId, StepDot> {
  const done: Record<StepId, boolean> = {
    pick: event.picks.length > 0,
    locate: event.origin != null,
    magnitude: event.magnitudes.length > 0,
  }
  const running = runningStep(event.pending)
  const dot = (id: StepId): StepDot => {
    if (running === id) {
      return "run"
    }
    return done[id] ? "done" : "empty"
  }
  return { pick: dot("pick"), locate: dot("locate"), magnitude: dot("magnitude") }
}

/** The running step, otherwise the first step that is not done. Null when every step is done. */
export function defaultOpenStep(dots: Record<StepId, StepDot>): StepId | null {
  const running = ORDER.find((id) => dots[id] === "run")
  if (running) {
    return running
  }
  return ORDER.find((id) => dots[id] !== "done") ?? null
}

export function pickResultLine(
  picks: { nslc: string }[],
  t: (key: string) => string
): string {
  return fill(t("inspector.result_picks"), {
    picks: String(picks.length),
    stations: String(stationCount(picks)),
  })
}

export function originResultParts(
  origin: {
    lat: number | null
    lon: number | null
    depth_km: number | null
    quality: string
    quality_fit: string
    quality_geometry: string
  } | null,
  t: (key: string) => string
): { line: string; quality: string } {
  return {
    line: fill(t("inspector.result_origin"), {
      lat: fixed(origin?.lat ?? null, 2),
      lon: fixed(origin?.lon ?? null, 2),
      depth: fixed(origin?.depth_km ?? null, 1),
    }),
    quality: origin ? qualityText(origin) : "",
  }
}

export function originResultLine(
  origin: Parameters<typeof originResultParts>[0],
  t: (key: string) => string
): string {
  const { line, quality } = originResultParts(origin, t)
  return quality === "" ? line : `${line} · ${quality}`
}

export function magnitudeResultLine(
  magnitudes: EventView["magnitudes"]
): string {
  const chosen = preferredMagnitude(magnitudes)
  if (!chosen) {
    return DASH
  }
  return `${chosen.mag_type} ${fixed(chosen.value, 1)}`
}

/** A disabled reason to print. Busy is omitted: the job bar already says what is happening. */
export function actionReason(
  message: MessageView | null,
  t: (key: string) => string
): string | null {
  if (!message || message.key === "event.busy") {
    return null
  }
  const text = fill(t(message.key), message.args)
  return text === "" ? null : text
}

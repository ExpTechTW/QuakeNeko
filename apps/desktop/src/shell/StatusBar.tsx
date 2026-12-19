import { useEffect, useState } from "react"
import { TriangleAlertIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import type { EventView } from "@/engine/client.ts"
import { depthText, fixed, preferredMagnitude } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { isDocumentVisible, subscribeVisibility } from "@/lib/visibility.ts"
import { magnitudeLabel } from "@/monitor/format.ts"
import { historyProgressDisplay } from "@/shell/job.ts"
import { clockMs, sMinusP } from "@/state/readout.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useLocale,
  useSessionSelector,
  useSessionStore,
  useWaveFrame,
  useWorkspace,
} from "@/state/provider.tsx"
import type { Cursor } from "@/state/workspace.ts"
import {
  formatClock,
  formatValue,
  rowLabel,
  sampleValue,
} from "@/wave/interact.ts"
import { useWaveReadout } from "@/wave/readout.ts"
import { cn } from "cn"

/** Cursor readout, S−P, event summary · problems, link stats, clocks, NTP. */
export function StatusBar() {
  const { t } = useLocale()
  const mode = useAppMode()
  const engine = useEngine()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const problems = useSessionSelector((state) => state.problemCount)
  const packetsPerS = useSessionSelector((state) => state.packetsPerS)
  const medianLatencyS = useSessionSelector((state) => state.medianLatencyS)
  const actions = useActions()
  const summary = eventSummary(event, t)
  const packets = fill(t("status.packets"), {
    n: packetsPerS.toFixed(1),
  })
  const latency = fill(t("status.latency"), {
    t: medianLatencyS === null ? "—" : `${medianLatencyS.toFixed(1)} s`,
  })
  return (
    <footer
      data-status-bar
      className="flex h-[22px] shrink-0 items-center gap-3 overflow-hidden border-t bg-panel px-2 font-mono text-ui-sm whitespace-nowrap text-muted-foreground"
    >
      <CursorReadout />
      <span
        data-ui="label"
        data-event-summary
        className="min-w-0 flex-1 truncate"
        title={summary}
      >
        {summary}
      </span>
      {problems > 0 ? (
        <button
          type="button"
          tabIndex={0}
          data-ui="control"
          data-problems
          title={t("status.problems_tip")}
          className="flex shrink-0 items-center gap-1 rounded-[3px] px-1 text-danger hover:bg-raised"
          onClick={() => {
            actions.setLogSeen(problems)
            void engine.openLogWindow().catch(() => undefined)
          }}
        >
          <TriangleAlertIcon className="size-3" />
          {problems}
        </button>
      ) : null}
      {mode === "live" ? (
        <>
          <span data-ui="label" className="shrink-0">
            {packets}
          </span>
          <span data-ui="label" className="shrink-0">
            {latency}
          </span>
        </>
      ) : mseed ? (
        <span data-ui="label" className="shrink-0">
          {fill(t("file.loaded_summary"), {
            files: String(mseed.files.length),
            channels: String(mseed.channels.length),
          })}
        </span>
      ) : (
        <span data-ui="label" className="shrink-0">
          {history?.state === "loading"
            ? (() => {
                const info = historyProgressDisplay(history.progress, t)
                const parts = [info.stageLabel]
                if (info.percent !== null) {
                  parts.push(`${info.percent}%`)
                }
                if (info.etaLabel) {
                  parts.push(info.etaLabel)
                }
                return parts.join(" · ")
              })()
            : history?.state === "ready"
              ? fill(t("history.loaded_summary"), {
                  channels: String(history.channels.length),
                })
              : t("history.none_loaded")}
        </span>
      )}
      <Clocks />
    </footer>
  )
}

function CursorReadout() {
  const cursor = useWorkspace((state) => state.cursor)
  if (!cursor) {
    return null
  }
  return <CursorReadoutActive cursor={cursor} />
}

function CursorReadoutActive({ cursor }: { cursor: Cursor }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const { frame } = useWaveFrame()
  const picks = useSessionSelector((state) => state.event?.picks ?? EMPTY_PICKS)
  // `Hz dB` on spectrogram rows and `x y` on spectra / particle rows, which the
  // store's `{ t, nslc }` cannot carry.
  const detail = useWaveReadout()
  const row = cursor.nslc
    ? frame?.rows.find((item) => item.label === cursor.nslc)
    : undefined
  const value =
    frame && row && (row.mode === "columns" || row.mode === "polyline")
      ? sampleValue(frame, row, cursor.t)
      : null
  const sp = sMinusP(picks, cursor.nslc)
  return (
    <span data-ui="label" data-readout="status" className="flex shrink-0 gap-2">
      <span className="text-foreground">
        {clockMs(cursor.t, offsetSeconds)}
      </span>
      {cursor.nslc ? <span>{rowLabel(cursor.nslc)}</span> : null}
      {detail !== null ? (
        <span data-readout-detail>{detail}</span>
      ) : value !== null ? (
        <span>
          {formatValue(value)} {t("status.counts")}
        </span>
      ) : null}
      {sp ? (
        <span data-sp className="text-foreground">
          {fill(t("status.s_minus_p"), {
            s: sp.seconds.toFixed(1),
            km: sp.km.toFixed(0),
          })}
        </span>
      ) : null}
    </span>
  )
}

const EMPTY_PICKS: NonNullable<EventView["picks"]> = []

function eventSummary(
  event: EventView | null,
  t: (key: string) => string
): string {
  const origin = event?.origin ?? null
  const magnitude = preferredMagnitude(
    event?.magnitudes ?? [],
    origin?.depth_km ?? null
  )
  if (!origin && !magnitude) {
    return "—"
  }
  const parts: string[] = []
  if (magnitude) {
    parts.push(
      magnitudeLabel(
        magnitude.value,
        magnitude.mag_type,
        magnitude.lower_bound === true
      )
    )
  }
  if (origin) {
    parts.push(
      fill(t("status.origin"), {
        lat: fixed(origin.lat, 2),
        lon: fixed(origin.lon, 2),
        depth: depthText(origin.depth_km, origin.depth_fixed, 1, t),
      })
    )
    if (origin.quality) {
      parts.push(origin.quality)
    }
  }
  return parts.join(" · ")
}

/** The engine's clock now: its last `now` plus the time since it arrived. */
function engineEpoch(now: number | null, clockAt: number): number | null {
  return now === null
    ? null
    : now + (clockAt === 0 ? 0 : (performance.now() - clockAt) / 1000)
}

/**
 * Local and UTC clocks from the engine's now, ticking with `performance.now()`.
 * They show whole seconds, so they re-render only when the engine's second
 * turns over (a timer set for that moment, re-aimed when a stats notice moves
 * the clock), and not at all while the page is hidden.
 */
function Clocks() {
  const { t } = useLocale()
  const sessions = useSessionStore()
  const hasClock = useSessionSelector((state) => state.now !== null)
  // Primitives: every stats notice carries a new `ntp` object.
  const synced = useSessionSelector((state) => state.ntp.synced)
  const offsetMs = useSessionSelector((state) =>
    state.ntp.synced ? Math.round(state.ntp.offset_s * 1000) : null
  )
  const { zone, offsetSeconds } = useTimeZone()
  const [, tick] = useState(0)
  useEffect(() => {
    if (!hasClock) {
      return undefined
    }
    let timer = 0
    let shown = Number.NaN
    let base = sessions.getState()
    const aim = () => {
      window.clearTimeout(timer)
      timer = 0
      if (!isDocumentVisible()) {
        return
      }
      const epoch = engineEpoch(base.now, base.clockAt)
      if (epoch === null) {
        return
      }
      const second = Math.floor(epoch)
      if (second !== shown) {
        shown = second
        tick((value) => value + 1)
      }
      const wait = Math.max(1, Math.ceil((second + 1 - epoch) * 1000))
      timer = window.setTimeout(aim, wait)
    }
    aim()
    const stopSession = sessions.subscribe(() => {
      const next = sessions.getState()
      if (next.now !== base.now || next.clockAt !== base.clockAt) {
        base = next
        aim()
      }
    })
    const stopVisibility = subscribeVisibility(aim)
    return () => {
      window.clearTimeout(timer)
      stopSession()
      stopVisibility()
    }
  }, [hasClock, sessions])
  const { now, clockAt } = sessions.getState()
  const epoch = engineEpoch(now, clockAt)
  return (
    <span className="flex shrink-0 items-center gap-3">
      {zone !== "utc" ? (
        <span data-ui="label" data-clock="local">
          {t("clock.local")}{" "}
          {epoch === null ? "—" : formatClock(epoch, offsetSeconds)}
        </span>
      ) : null}
      <span data-ui="label" data-clock="utc">
        {t("clock.utc")} {epoch === null ? "—" : formatClock(epoch, 0)}
      </span>
      <span
        data-led="ntp"
        data-state={synced ? "live" : "off"}
        aria-label={t("clock.ntp")}
        title={
          synced
            ? fill(t("settings.ntp_synced"), {
                ms: String(offsetMs),
              })
            : t("settings.ntp_unsynced")
        }
        className={cn("size-1.5 rounded-full", synced ? "bg-live" : "bg-dim")}
      />
    </span>
  )
}

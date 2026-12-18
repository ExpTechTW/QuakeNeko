import { useEffect, useMemo, useRef, useState } from "react"
import { FileUpIcon, HistoryIcon, Maximize2Icon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventView, RowSpec } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { localStamp } from "@/event/format.ts"
import {
  eventFocusWindow,
  locatedEventRows,
  magnitudeRowTitle,
} from "@/event/list.ts"
import { fill } from "@/i18n/index.ts"
import { magnitudeLabel } from "@/monitor/format.ts"
import { JobBar } from "@/shell/JobBar.tsx"
import { AlertBanner } from "@/shell/MonitorAlerts.tsx"
import { historyProgressDisplay } from "@/shell/job.ts"
import { useConfig } from "@/state/config.ts"
import { getKeybindingOverrides } from "@/state/keybindings.ts"
import { useChannelPrefs } from "@/state/prefs.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useFrameStore,
  useLocale,
  usePaneKeys,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { cn } from "cn"
import { toNslc } from "@/state/workspace.ts"
import { usePickCommands } from "@/wave/commands.ts"
import { waveKeyAction } from "@/wave/keys.ts"
import { hasPick } from "@/wave/marks.ts"
import { WaveStage, type WaveStageHandle } from "@/wave/WaveStage.tsx"
import { WaveToolbar } from "@/wave/WaveToolbar.tsx"
import { PaneFrame } from "./PaneFrame.tsx"

const VIEWPORT = "main"

function useDebounced<T>(value: T, delay: number): T {
  const [debounced, setDebounced] = useState(value)
  useEffect(() => {
    const id = window.setTimeout(() => setDebounced(value), delay)
    return () => window.clearTimeout(id)
  }, [delay, value])
  return debounced
}

/**
 * The wave clipboard (docs/DESIGN.md, "Wave pane"): toolbar, the live
 * window's alert banner, job bar and rows. Sends the engine viewport with
 * the store's real window and handles the wave pane's keys.
 */
export function WavePane({ compact = false }: { compact?: boolean }) {
  const engine = useEngine()
  const mode = useAppMode()
  const store = useWorkspaceStore()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const picks = usePickCommands()
  const { t, locale } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const rows = useWorkspace((state) => state.rows)
  const timeWindow = useWorkspace((state) => state.window)
  const filter = useWorkspace((state) => state.filter)
  const spectroWindowS = useConfig((view) => view.display.spectro_window_s)
  const { channelSpectroWindowS } = useChannelPrefs()
  const frames = useFrameStore()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const lastProblem = useSessionSelector((state) =>
    state.problems.length > 0 ? state.problems[state.problems.length - 1] : null
  )
  const eventRef = useRef(event)
  eventRef.current = event
  // Measured together, so the axis width never mixes two devicePixelRatios
  // (as when the window moves to another screen).
  const [width, setWidth] = useState({ device: 0, css: 0 })
  const plotWidth = useDebounced(width, 80)
  const stage = useRef<WaveStageHandle>(null)

  const specRows = useMemo<RowSpec[]>(
    () =>
      rows.flatMap<RowSpec>((row) => {
        const nslc = toNslc(row.nslc)
        if (!nslc) {
          return []
        }
        if (row.kind === "spectrogram") {
          return [
            {
              nslc,
              kind: row.kind,
              spectro_window_s:
                channelSpectroWindowS[row.nslc] ?? spectroWindowS,
            },
          ]
        }
        return [{ nslc, kind: row.kind }]
      }),
    [channelSpectroWindowS, rows, spectroWindowS]
  )

  useEffect(() => {
    if (plotWidth.device <= 0) {
      return undefined
    }
    const id = window.setTimeout(() => {
      void engine
        .setViewport({
          id: VIEWPORT,
          rows: specRows,
          window: timeWindow,
          px_width: plotWidth.device,
          display: {
            utc_offset_secs: offsetSeconds,
            filter,
            axis_px_width: plotWidth.css,
          },
        })
        .catch(() => undefined)
    }, 40)
    return () => window.clearTimeout(id)
  }, [engine, filter, offsetSeconds, plotWidth, specRows, timeWindow])

  useEffect(() => {
    return () => {
      void engine.removeViewport(VIEWPORT).catch(() => undefined)
    }
  }, [engine])

  usePaneKeys("wave", (key) => {
    const action = waveKeyAction(key, getKeybindingOverrides())
    if (!action) {
      return false
    }
    const state = store.getState()
    switch (action.kind) {
      case "escape":
        return stage.current?.cancelDrag() ?? false
      case "pan":
        actions.pan(action.fraction, now())
        return true
      case "zoom":
        actions.zoom(action.factor, now())
        return true
      case "back":
        actions.back()
        return true
      case "live":
        if (mode === "live") {
          events.returnToLive()
        }
        return true
      case "view":
        if (state.rows.length === 0) {
          return false
        }
        if (state.selection.length > 0) {
          actions.setKind(state.selection, action.rowKind)
        } else {
          actions.setAllKind(action.rowKind)
        }
        return true
      case "filter":
        actions.toggleFilter()
        return true
      case "place": {
        if (mode !== "manual") {
          return false
        }
        const cursor = state.cursor
        if (!cursor?.nslc || !Number.isFinite(cursor.t)) {
          return false
        }
        const row = frames.wave.frame?.rows.find(
          (item) => item.label === cursor.nslc
        )
        if (!row || row.mode === "xy") {
          return false
        }
        picks.place(cursor.nslc, action.phase, cursor.t)
        return true
      }
      case "polarity":
      case "weight":
      case "delete":
      case "associate":
      case "unassociate":
      case "nudge": {
        if (mode !== "manual") {
          return false
        }
        // The pick under the pointer, else the selected one (docs/DESIGN.md,
        // "Workspace": keys act on the selected or hovered pick).
        const current = eventRef.current
        const hovered = stage.current?.hoveredPick() ?? null
        const id = hasPick(current, hovered)
          ? hovered
          : hasPick(current, state.selectedPick)
            ? state.selectedPick
            : null
        if (id === null) {
          return false
        }
        switch (action.kind) {
          case "polarity":
            picks.polarity(id, action.polarity)
            break
          case "weight":
            picks.weight(id, action.weight)
            break
          case "delete":
            picks.remove(id)
            break
          case "associate":
            picks.associate(id)
            break
          case "unassociate":
            picks.unassociate(id)
            break
          case "nudge": {
            const target =
              current?.picks.find((p) => p.id === id) ??
              current?.other_picks.find((p) => p.id === id)
            if (target && Number.isFinite(target.time)) {
              picks.move(id, target.time + action.deltaS)
            }
            break
          }
        }
        return true
      }
      case "select":
        if (action.step < 0) {
          actions.selectPrev()
        } else {
          actions.selectNext()
        }
        return true
      case "select_all":
        actions.selectAll()
        return true
    }
  })

  return (
    <PaneFrame pane="wave" className="flex-1">
      {!compact ? <WaveToolbar /> : null}
      {mode === "live" ? <AlertBanner /> : null}
      {!compact ? (
        <>
          <JobBar
            event={event}
            locale={locale}
            onCancel={() => {
              void engine.event({ type: "cancel_job" }).catch(() => undefined)
            }}
          />
          {event && locatedEventRows(event).length > 1 ? (
            <MultiEventStrip event={event} />
          ) : null}
        </>
      ) : null}
      {mode === "manual" && mseed === null && history?.state !== "ready" ? (
        <div
          data-manual-empty
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2.5 px-6 text-center"
        >
          {history?.state === "loading" ? (
            (() => {
              const info = historyProgressDisplay(history.progress, t)
              return (
                <div
                  data-history-progress
                  className="flex w-72 max-w-full flex-col items-center gap-2.5"
                >
                  <div className="flex items-center gap-2">
                    <Spinner className="size-4 text-accent" />
                    <p className="text-ui-lg font-medium text-foreground">
                      {info.stageLabel}
                    </p>
                  </div>
                  <div
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={info.percent ?? undefined}
                    className="relative h-1.5 w-full overflow-hidden rounded-full bg-border"
                  >
                    {info.fraction !== null ? (
                      <div
                        className="h-full rounded-full bg-accent transition-[width] duration-150 ease-out"
                        style={{ width: `${Math.round(info.fraction * 100)}%` }}
                      />
                    ) : (
                      <div className="h-full w-1/3 animate-pulse rounded-full bg-accent/80" />
                    )}
                  </div>
                  <div className="flex w-full items-center justify-between gap-2 font-mono text-ui-sm text-muted-foreground tabular-nums">
                    <span>
                      {info.percent !== null
                        ? `${info.percent}% (${info.done}/${info.total})`
                        : t("history.eta_estimating")}
                    </span>
                    <span>
                      {info.etaLabel ??
                        (info.percent !== null
                          ? t("history.eta_estimating")
                          : "")}
                    </span>
                  </div>
                </div>
              )
            })()
          ) : (
            <>
              <HistoryIcon className="size-6 text-muted-foreground" />
              <p className="text-ui-lg font-medium text-foreground">
                {t("mode.manual_empty_title")}
              </p>
              <p className="max-w-md text-ui-sm text-muted-foreground">
                {t("review.shell.empty_hint")}
              </p>
              {history?.state === "error" && history.error ? (
                <p className="max-w-md text-ui-sm text-danger">
                  {history.error}
                </p>
              ) : lastProblem ? (
                <p className="max-w-md text-ui-sm text-danger">{lastProblem}</p>
              ) : null}
              <div className="mt-2 flex flex-wrap items-center justify-center gap-2">
                <Button
                  data-ui="control"
                  data-file-empty-import
                  size="sm"
                  variant="default"
                  className="h-[calc(var(--control-h)+6px)] gap-1.5 px-3 text-ui"
                  onClick={() => {
                    void engine
                      .pickMseedFiles(false)
                      .catch((error: unknown) => {
                        reportToEngine(
                          "error",
                          `pickMseedFiles: ${String(error)}`
                        )
                      })
                  }}
                >
                  <FileUpIcon className="size-3.5" />
                  {t("file.import")}
                </Button>
              </div>
            </>
          )}
        </div>
      ) : (
        <WaveStage
          handle={stage}
          onWidth={(device, css) =>
            setWidth((current) =>
              current.device === device && current.css === css
                ? current
                : { device, css }
            )
          }
        />
      )}
    </PaneFrame>
  )
}

/**
 * Horizontal multi-earthquake switcher shown above the waveforms whenever
 * the workspace holds 2+ events (e.g. a 30-min / 1-hour historical scan or
 * aftershock sequence). Clicking a pill selects the event and zooms directly
 * to its waveform window; "Full range" restores the entire loaded span.
 */
function MultiEventStrip({ event }: { event: EventView }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const rows = locatedEventRows(event)
  const locked = event.pending !== null

  const bounds =
    history?.state === "ready" && history.t0 !== null && history.t1 !== null
      ? { t0: history.t0, t1: history.t1 }
      : mseed && mseed.t0 !== null && mseed.t1 !== null
        ? { t0: mseed.t0, t1: mseed.t1 }
        : null

  return (
    <div
      data-multi-event-strip
      className="flex h-[calc(var(--control-h)+10px)] shrink-0 items-center gap-1.5 border-b bg-panel/80 px-2"
    >
      <span className="inline-flex h-5 shrink-0 items-center rounded-[3px] border border-accent/40 bg-accent/10 px-1.5 text-ui-sm font-medium text-accent">
        {fill(t("events.multi_count"), { n: String(rows.length) })}
      </span>
      <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
        {rows.map((row) => {
          const timeText =
            row.time === null
              ? "—"
              : localStamp(row.time, offsetSeconds).slice(11)
          const magnitude =
            event.events.find((item) => item.id === row.id)?.magnitude ?? null
          const magnitudeText = magnitudeLabel(
            magnitude?.value,
            magnitude?.type,
            magnitude?.lower_bound === true
          )
          return (
            <button
              tabIndex={0}
              key={row.id}
              type="button"
              data-ui="control"
              data-strip-event={row.id}
              data-current={row.current ? "true" : "false"}
              disabled={locked}
              title={magnitudeRowTitle(row, t) ?? timeText}
              className={cn(
                "inline-flex h-[calc(var(--control-h)+2px)] shrink-0 items-center gap-1.5 rounded-[3px] border px-2 font-mono text-ui-sm tabular-nums transition-colors disabled:opacity-50",
                row.current
                  ? "border-accent bg-accent/15 text-foreground"
                  : "border-border bg-raised/50 text-muted-foreground hover:border-foreground/30 hover:text-foreground"
              )}
              onClick={() => {
                if (!row.current) {
                  events.command({ type: "select_event", id: row.id })
                }
                const win = eventFocusWindow(row.time, bounds)
                if (win) {
                  actions.enterEventWindow(
                    { kind: "fixed", t0: win.t0, t1: win.t1 },
                    { push: true, now: now() }
                  )
                }
              }}
            >
              <span className="font-semibold">{row.label}</span>
              <span>{timeText}</span>
              {magnitudeText !== "—" ? (
                <span className="font-semibold text-foreground">
                  {magnitudeText}
                </span>
              ) : null}
            </button>
          )
        })}
      </div>
      {bounds ? (
        <Button
          data-ui="control"
          data-strip-fit-all
          size="xs"
          variant="ghost"
          className="h-[calc(var(--control-h)+2px)] shrink-0 gap-1 px-2 text-ui-sm text-muted-foreground hover:text-foreground"
          title={t("history.fit_range_tip")}
          onClick={() => {
            actions.setWindow(
              { kind: "fixed", t0: bounds.t0, t1: bounds.t1 },
              { push: true, now: now() }
            )
          }}
        >
          <Maximize2Icon className="size-3" />
          {t("events.fit_all")}
        </Button>
      ) : null}
    </div>
  )
}

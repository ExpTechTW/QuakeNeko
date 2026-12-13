import { useEffect, useMemo, useRef, useState } from "react"
import { FileUpIcon, HistoryIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { RowSpec } from "@/engine/client.ts"
import { JobBar } from "@/shell/JobBar.tsx"
import {
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useFrameStore,
  useLocale,
  usePaneKeys,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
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
 * The wave clipboard (docs/DESIGN.md, "Wave pane"): toolbar, job bar and
 * rows. Sends the engine viewport with the store's real window and handles
 * the wave pane's keys.
 */
export function WavePane() {
  const engine = useEngine()
  const mode = useAppMode()
  const store = useWorkspaceStore()
  const actions = useActions()
  const now = useEngineNow()
  const picks = usePickCommands()
  const { t, locale } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const rows = useWorkspace((state) => state.rows)
  const timeWindow = useWorkspace((state) => state.window)
  const filter = useWorkspace((state) => state.filter)
  const frames = useFrameStore()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const eventRef = useRef(event)
  eventRef.current = event
  // Measured together, so the axis width never mixes two devicePixelRatios
  // (as when the window moves to another screen).
  const [width, setWidth] = useState({ device: 0, css: 0 })
  const plotWidth = useDebounced(width, 80)
  const stage = useRef<WaveStageHandle>(null)

  const specRows = useMemo<RowSpec[]>(
    () =>
      rows.flatMap((row) => {
        const nslc = toNslc(row.nslc)
        return nslc ? [{ nslc, kind: row.kind }] : []
      }),
    [rows]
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
    const action = waveKeyAction(key)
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
          actions.goLive()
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
      <WaveToolbar />
      <JobBar
        event={event}
        locale={locale}
        onCancel={() => {
          void engine.event({ type: "cancel_job" }).catch(() => undefined)
        }}
      />
      {mode === "file" && mseed === null ? (
        <div
          data-file-empty
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center"
        >
          <p className="text-[13px] font-medium text-foreground">
            {t("file.empty_title")}
          </p>
          <p className="max-w-md text-[11px] text-muted-foreground">
            {t("file.empty_hint")}
          </p>
          <Button
            data-ui="control"
            data-file-empty-import
            size="sm"
            variant="default"
            className="mt-1 gap-1.5"
            onClick={() => {
              void engine.pickMseedFiles(false).catch(() => undefined)
            }}
          >
            <FileUpIcon className="size-3.5" />
            {t("file.import")}
          </Button>
        </div>
      ) : mode === "history" && history?.state !== "ready" ? (
        <div
          data-history-empty
          className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2.5 px-6 text-center"
        >
          {history?.state === "loading" ? (
            <>
              <Spinner className="size-5 text-accent" />
              <p className="text-[13px] font-medium text-foreground">
                {t("history.loading")}
              </p>
            </>
          ) : (
            <>
              <HistoryIcon className="size-6 text-muted-foreground" />
              <p className="text-[13px] font-medium text-foreground">
                {t("history.empty_title")}
              </p>
              <p className="max-w-md text-[11px] text-muted-foreground">
                {t("history.empty_hint")}
              </p>
              {history?.state === "error" && history.error ? (
                <p className="max-w-md text-[11px] text-danger">
                  {history.error}
                </p>
              ) : null}
              <div className="mt-1 flex flex-wrap items-center justify-center gap-1.5">
                {[
                  { secs: 300, key: "history.quick_5m" },
                  { secs: 600, key: "history.quick_10m" },
                  { secs: 1800, key: "history.quick_30m" },
                  { secs: 3600, key: "history.quick_1h" },
                ].map((preset) => (
                  <Button
                    key={preset.secs}
                    data-ui="control"
                    data-history-quick={preset.secs}
                    size="xs"
                    variant="outline"
                    onClick={() => {
                      const t1 = Math.floor(now()) - 90
                      const t0 = t1 - preset.secs
                      void engine.fetchHistory(t0, t1).catch(() => undefined)
                    }}
                  >
                    {t(preset.key)}
                  </Button>
                ))}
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

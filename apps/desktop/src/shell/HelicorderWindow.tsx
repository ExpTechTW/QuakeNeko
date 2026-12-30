import { useEffect, useMemo, useRef } from "react"
import { SlidersHorizontalIcon, XIcon } from "lucide-react"

import { NekoLogo } from "@/components/NekoLogo.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { HELICORDER_ID } from "@/engine/client.ts"
import { localStamp, zoneLabel } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useEngine,
  useKeyRegistry,
  useLocale,
  useSessionSelector,
  useWorkspace,
} from "@/state/provider.tsx"
import { versionLabel } from "@/state/updater.ts"
import { nslcKey } from "@/state/workspace.ts"
import { OperationErrorBanner, reportOperationFailure } from "@/state/operationError.tsx"
import { HelicorderStage } from "@/wave/HelicorderStage.tsx"
import { channelText } from "@/wave/helicorder.ts"
import { formatClock } from "@/wave/interact.ts"

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false
  }
  const tag = target.tagName
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  )
}

/**
 * Standalone Helicorder window (`window.__QN_WINDOW_PARAMS__.mode === "helicorder"`).
 * Shares live (or parent manual) engine data without interrupting the main window.
 */
export function HelicorderWindow({
  initialNslc,
  sourceMode,
  viewportId = HELICORDER_ID,
}: {
  initialNslc: string | null
  sourceMode: "live" | "manual"
  viewportId?: string
}) {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = useActions()
  const keys = useKeyRegistry()
  const { zone, offsetSeconds, setZone } = useTimeZone()
  const heli = useWorkspace((state) => state.heli)
  const waveWindow = useWorkspace((state) => state.window)
  const stations = useSessionSelector((state) => state.stations)
  const version = useSessionSelector((state) => state.version)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const manualAlignedRef = useRef(false)

  // Apply initial channel on mount if passed via window params.
  useEffect(() => {
    if (initialNslc) {
      actions.setHeli({ nslc: initialNslc, follow: false })
    }
  }, [actions, initialNslc])

  // Fallback: if no channel was requested, pick the first vertical channel once stations arrive.
  useEffect(() => {
    if (heli.nslc !== null || stations.length === 0) {
      return
    }
    let fallback: string | null = null
    for (const station of stations) {
      for (const ch of station.channels) {
        const key = nslcKey({
          net: station.id.net,
          sta: station.id.sta,
          loc: ch.loc,
          cha: ch.cha,
        })
        if (ch.cha.toUpperCase().endsWith("Z")) {
          actions.setHeli({ nslc: key, follow: false })
          return
        }
        if (fallback === null) {
          fallback = key
        }
      }
    }
    if (fallback !== null) {
      actions.setHeli({ nslc: fallback, follow: false })
    }
  }, [actions, heli.nslc, stations])

  // When opened from a manual window, align the helicorder end to the loaded archive/file end once.
  useEffect(() => {
    if (
      sourceMode !== "manual" ||
      manualAlignedRef.current ||
      heli.end !== null
    ) {
      return
    }
    const endEpoch =
      mseed && Number.isFinite(mseed.t1)
        ? mseed.t1
        : history?.state === "ready" &&
            history.t1 !== null &&
            Number.isFinite(history.t1)
          ? history.t1
          : null
    if (endEpoch !== null) {
      manualAlignedRef.current = true
      actions.setHeli({ end: endEpoch })
    }
  }, [actions, heli.end, history, mseed, sourceMode])

  // Forward keyboard shortcuts (←, →, End) to the helicorder pane handler.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (isEditableTarget(event.target)) {
        return
      }
      if (keys.dispatch("top", event)) {
        event.preventDefault()
      }
    }
    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [keys])

  // Keep native window title in sync with the active channel.
  useEffect(() => {
    const ver = version ? versionLabel(version) : ""
    const base = ver ? `QuakeNeko • ${ver}` : "QuakeNeko"
    const ch = heli.nslc ? ` · ${channelText(heli.nslc)}` : ""
    const title = `${base} — ${t("panel.helicorder")}${ch}`
    document.title = title
    void import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) => getCurrentWindow().setTitle(title))
      .catch(() => undefined)
  }, [heli.nslc, t, version])

  const stationName = useMemo(() => {
    if (!heli.nslc) {
      return ""
    }
    const [net, sta] = heli.nslc.split(".")
    const found = stations.find(
      (item) => item.id.net === net && item.id.sta === sta
    )
    return found?.name && found.name !== sta ? found.name : ""
  }, [heli.nslc, stations])

  const tzLabel = zoneLabel(offsetSeconds)

  // Memoised so the (memoised) stage skips this window's other re-renders.
  const toolbarStart = useMemo(
    () => (
      <div className="mr-1 flex shrink-0 items-center gap-1.5 border-r pr-2">
        <NekoLogo className="size-4 shrink-0" />
        <span
          data-ui="label"
          className="text-ui-sm font-medium whitespace-nowrap text-foreground"
        >
          {t("panel.helicorder")}
        </span>
      </div>
    ),
    [t]
  )

  const toolbarEnd = useMemo(
    () =>
      waveWindow.kind === "fixed" ? (
        <div className="flex shrink-0 items-center gap-1">
          <Button
            data-ui="control"
            data-heli-analyze
            size="xs"
            variant="default"
            className="gap-1 px-2 text-ui-sm"
            onClick={() => {
              void engine
                .openManualWindow({
                  tab: "history",
                  t0: waveWindow.t0,
                  t1: waveWindow.t1,
                })
                .catch((error: unknown) =>
                  reportOperationFailure("open_window", error)
                )
            }}
          >
            <SlidersHorizontalIcon className="size-3" />
            <span>
              {fill(t("heli.analyze_selection"), {
                time: formatClock(waveWindow.t0 + 60, offsetSeconds),
              })}
            </span>
          </Button>
          <Button
            data-ui="control"
            size="icon-xs"
            variant="ghost"
            aria-label={t("action.close")}
            onClick={() => actions.goLive()}
          >
            <XIcon className="size-3" />
          </Button>
        </div>
      ) : null,
    [actions, engine, offsetSeconds, t, waveWindow]
  )

  return (
    <div className="flex h-svh w-svw flex-col overflow-hidden bg-background text-ui text-foreground select-none">
      <OperationErrorBanner />
      <div className="min-h-0 flex-1">
        <HelicorderStage
          standalone
          viewportId={viewportId}
          toolbarStart={toolbarStart}
          toolbarEnd={toolbarEnd}
        />
      </div>
      <footer className="flex h-[24px] shrink-0 items-center gap-3 border-t bg-panel px-2.5 font-mono text-ui-sm text-muted-foreground">
        <span className="shrink-0 truncate text-foreground/90">
          {heli.nslc ? channelText(heli.nslc) : t("heli.channel_none")}
          {stationName ? (
            <span className="ml-1.5 font-sans text-muted-foreground">
              {stationName}
            </span>
          ) : null}
        </span>
        <span className="min-w-0 flex-1 truncate text-center">
          <CursorStamp tzLabel={tzLabel} />
        </span>
        <button
          type="button"
          tabIndex={0}
          data-ui="control"
          className="shrink-0 rounded-[3px] px-1.5 py-0.5 text-micro text-muted-foreground hover:bg-raised hover:text-foreground"
          onClick={() => setZone(zone === "taipei" ? "utc" : "taipei")}
        >
          {tzLabel}
        </button>
      </footer>
    </div>
  )
}

/**
 * The time under the pointer, or the click hint. It reads the cursor itself,
 * so a pointer moving over the lines re-renders only this, not the window.
 */
function CursorStamp({ tzLabel }: { tzLabel: string }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const cursor = useWorkspace((state) => state.cursor)
  return cursor ? (
    <span className="text-foreground tabular-nums">
      {localStamp(cursor.t, offsetSeconds)} {tzLabel}
    </span>
  ) : (
    <span className="font-sans text-muted-foreground/80">
      {t("heli.click_hint")}
    </span>
  )
}

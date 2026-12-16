import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { DownloadIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  GlobalStationEntry,
  HistorySourceCatalog,
  Station,
} from "@/engine/client.ts"
import { stationId } from "@/engine/nslc.ts"
import { reportToEngine } from "@/engine/report.ts"
import { zoneLabel } from "@/event/format.ts"
import { fill } from "@/i18n/index.ts"
import { useFollowedDraft } from "@/lib/useFollowedDraft.ts"
import { historyProgressDisplay } from "@/shell/job.ts"
import {
  configActions,
  useConfigState,
  useHistorySources,
  useSection,
} from "@/state/config.ts"
import {
  useEngine,
  useEngineNow,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import { HistoryReportChip } from "./HistoryReportChip.tsx"
import { HistoryStationPicker } from "./HistoryStationPicker.tsx"
import {
  buildHistoryTargets,
  historyStationKey,
  listedHistoryKeys,
} from "./historyTargets.ts"
import { HISTORY_SPANS, HistoryTimePicker } from "./HistoryTimePicker.tsx"

/** The listed span closest above `t0`–`t1`, or the longest. */
function nearestSpan(t0: number, t1: number): number {
  const diff = Math.round(t1 - t0)
  const nearest = HISTORY_SPANS.find((s) => s.secs >= diff)
  return nearest ? nearest.secs : HISTORY_SPANS[HISTORY_SPANS.length - 1].secs
}

/** The span of a loaded window when it is one of the listed spans. */
function listedSpan(
  t0: number | null | undefined,
  t1: number | null | undefined
): number | undefined {
  if (t0 === null || t0 === undefined || t1 === null || t1 === undefined) {
    return undefined
  }
  if (t1 <= t0) {
    return undefined
  }
  const diff = Math.round(t1 - t0)
  return HISTORY_SPANS.some((s) => s.secs === diff) ? diff : undefined
}

/** A fetch the engine refused, such as one naming a source just disabled. */
function reportFetchError(error: unknown): void {
  reportToEngine("error", `fetchHistory: ${String(error)}`)
}

/**
 * History-mode query bar (3-step time-first workflow):
 * 1. Pick start time & duration (`HistoryTimePicker`)
 * 2. Pick stations verified to have data in `[t0, t1]` (Map or List)
 * 3. Click Fetch
 */
export function HistoryQueryBar({
  initialT0,
  initialT1,
}: {
  initialT0: number | null
  initialT1: number | null
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const engine = useEngine()
  const now = useEngineNow()
  const history = useSessionSelector((state) => state.history)
  // The engine lists the archives (decision C1) and keeps the selection and
  // picker mode app-wide (decision C2, the `stations` section). A fetch
  // names archives by id; the engine resolves them and the fallbacks.
  const historySources = useHistorySources()
  const stations = useSection("stations")
  // The selection is the engine's once its first view came.
  const stationsReady = useConfigState((state) => state.ready)
  const selectedKeys = useMemo(
    () => new Set(stations.history_selection),
    [stations.history_selection]
  )
  const pickerMode = stations.picker_mode
  const [availableCatalogs, setAvailableCatalogs] = useState<
    Map<string, HistorySourceCatalog>
  >(() => new Map())
  const [listProbing, setListProbing] = useState(false)
  const [probeRefreshToken, setProbeRefreshToken] = useState(0)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [search, setSearch] = useState("")
  const [searchJumpTargets, setSearchJumpTargets] = useState<
    GlobalStationEntry[]
  >([])
  // The query (start and span) follows the engine's loaded window until the
  // user changes it; a fetch hands it over. Without a loaded window it keeps
  // what it shows: the opening window's, or the last quarter hour.
  const loadedT0 = history?.t0
  const loadedStart =
    loadedT0 !== null && loadedT0 !== undefined
      ? Math.floor(loadedT0)
      : undefined
  const loadedSpan = listedSpan(loadedT0, history?.t1)
  const start = useFollowedDraft(loadedStart, () =>
    initialT0 !== null
      ? Math.floor(initialT0)
      : Math.floor((now() - 900) / 10) * 10
  )
  const span = useFollowedDraft(loadedSpan, () =>
    initialT0 !== null && initialT1 !== null
      ? nearestSpan(initialT0, initialT1)
      : 600
  )
  const startEpoch = start.draft
  const spanS = span.draft
  const { edit: editStart, commit: commitStart } = start
  const { edit: editSpan, commit: commitSpan } = span
  const loading = history?.state === "loading"
  const autoFetched = useRef(false)

  const clock = Math.floor(now())
  const validStart = Number.isFinite(startEpoch) && startEpoch < clock
  const queryTimeRange = validStart
    ? {
        t0: startEpoch,
        t1: Math.min(clock, startEpoch + spanS),
      }
    : null
  const tzLabel = zoneLabel(offsetSeconds)

  // Clear previously probed availability whenever the time window changes.
  useEffect(() => {
    setAvailableCatalogs((prev) => (prev.size === 0 ? prev : new Map()))
  }, [startEpoch, spanS])

  // Allow catalog rows in manual mode to populate the time window and open station selection.
  useEffect(() => {
    const onPickTime = (ev: Event) => {
      const detail = (ev as CustomEvent<{ t0?: number; t1?: number }>).detail
      if (
        !detail ||
        typeof detail.t0 !== "number" ||
        typeof detail.t1 !== "number" ||
        !Number.isFinite(detail.t0) ||
        !Number.isFinite(detail.t1) ||
        detail.t1 <= detail.t0
      ) {
        return
      }
      editStart(Math.floor(detail.t0))
      editSpan(nearestSpan(detail.t0, detail.t1))
      setPickerOpen(true)
    }
    window.addEventListener("qn:history-pick-time", onPickTime)
    return () => window.removeEventListener("qn:history-pick-time", onPickTime)
  }, [editSpan, editStart])

  // Global station search powers the map's "fly to station" jump chip.
  useEffect(() => {
    const trimmed = search.trim()
    if (!pickerOpen || trimmed.length < 2) {
      setSearchJumpTargets([])
      return
    }
    let cancelled = false
    const timer = window.setTimeout(() => {
      void engine
        .searchGlobalStations(trimmed, 12)
        .then((list) => {
          if (!cancelled) {
            setSearchJumpTargets(list)
          }
        })
        .catch(() => {
          if (!cancelled) {
            setSearchJumpTargets([])
          }
        })
    }, 120)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
    }
  }, [engine, pickerOpen, search])

  const mergeProbedResults = useCallback((results: HistorySourceCatalog[]) => {
    setAvailableCatalogs((prev) => {
      // Nothing found keeps the same map, so an empty answer renders nothing.
      if (results.every((item) => item.stations.length === 0)) {
        return prev
      }
      const next = new Map(prev)
      for (const item of results) {
        if (item.stations.length === 0) {
          continue
        }
        const existing = next.get(item.id)
        const byCode = new Map<string, Station>()
        for (const st of existing?.stations ?? []) {
          byCode.set(stationId(st), st)
        }
        for (const st of item.stations) {
          byCode.set(stationId(st), st)
        }
        const list = [...byCode.values()].sort((a, b) =>
          stationId(a).localeCompare(stationId(b))
        )
        next.set(item.id, {
          id: item.id,
          stations: list,
          error: null,
        })
      }
      return next
    })
  }, [])

  // If the user opens the picker directly in List mode with no probed results
  // yet for this time window, probe the default Taiwan + Ryukyu region once.
  // The window is read here, not from `queryTimeRange` (a new object every
  // render): an empty answer re-renders, and must not probe again.
  useEffect(() => {
    if (
      !pickerOpen ||
      pickerMode !== "list" ||
      !validStart ||
      availableCatalogs.size > 0 ||
      historySources.length === 0
    ) {
      return
    }
    let cancelled = false
    setListProbing(true)
    void engine
      .probeHistoryRegion({
        sourceIds: historySources.map((src) => src.id),
        minLat: 19.0,
        maxLat: 27.5,
        minLon: 118.0,
        maxLon: 126.2,
        t0: startEpoch,
        t1: Math.min(Math.floor(now()), startEpoch + spanS),
      })
      .then((results) => {
        if (!cancelled) {
          mergeProbedResults(results)
        }
      })
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) {
          setListProbing(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [
    availableCatalogs.size,
    engine,
    historySources,
    mergeProbedResults,
    now,
    pickerMode,
    pickerOpen,
    probeRefreshToken,
    spanS,
    startEpoch,
    validStart,
  ])

  // Auto-fetch once when opened from Auto/Helicorder mode with a specific [t0, t1] window,
  // but ONLY if at least one station is selected; otherwise open the station picker first.
  // Waits for the engine's selection.
  useEffect(() => {
    if (
      autoFetched.current ||
      initialT0 === null ||
      initialT1 === null ||
      !stationsReady
    ) {
      return
    }
    autoFetched.current = true
    const chosenTargets = buildHistoryTargets(
      historySources,
      availableCatalogs,
      selectedKeys
    )
    if (chosenTargets.length > 0) {
      void engine
        .fetchHistory(initialT0, initialT1, chosenTargets)
        .catch(reportFetchError)
    } else {
      setPickerOpen(true)
    }
  }, [
    availableCatalogs,
    engine,
    historySources,
    initialT0,
    initialT1,
    selectedKeys,
    stationsReady,
  ])

  function updateStations(patch: Record<string, unknown>) {
    void configActions(engine)
      .set("stations", patch)
      .catch((error: unknown) => {
        reportToEngine("error", `history selection: ${String(error)}`)
      })
  }

  function updateSelection(next: Set<string>) {
    updateStations({ history_selection: [...next] })
  }

  function toggleStation(key: string) {
    const next = new Set(selectedKeys)
    if (next.has(key)) {
      next.delete(key)
    } else {
      next.add(key)
    }
    updateSelection(next)
  }

  function batchSelectKeys(keys: string[]) {
    if (keys.length === 0) {
      return
    }
    const next = new Set(selectedKeys)
    for (const k of keys) {
      next.add(k)
    }
    updateSelection(next)
  }

  function toggleSourceAll(sourceId: string, stations: Station[]) {
    const keys = stations.map((st) => historyStationKey(sourceId, st))
    const allChosen = keys.length > 0 && keys.every((k) => selectedKeys.has(k))
    const next = new Set(selectedKeys)
    for (const k of keys) {
      if (allChosen) {
        next.delete(k)
      } else {
        next.add(k)
      }
    }
    updateSelection(next)
  }

  function selectAllAvailable() {
    const next = new Set(selectedKeys)
    for (const src of historySources) {
      const cat = availableCatalogs.get(src.id)
      if (!cat) {
        continue
      }
      for (const st of cat.stations) {
        next.add(historyStationKey(src.id, st))
      }
    }
    updateSelection(next)
  }

  function clearAllStations() {
    updateSelection(new Set())
  }

  function switchPickerMode(next: "list" | "map") {
    if (next !== pickerMode) {
      updateStations({ picker_mode: next })
    }
  }

  const targets = buildHistoryTargets(
    historySources,
    availableCatalogs,
    selectedKeys
  )
  const selectedStationCount = listedHistoryKeys(
    historySources,
    selectedKeys
  ).size
  const selectedSourceCount = targets.length

  function submit() {
    const nowS = Math.floor(now())
    if (!Number.isFinite(startEpoch) || startEpoch >= nowS) {
      return
    }
    const t0 = startEpoch
    const t1 = Math.min(nowS, t0 + spanS)
    if (t1 <= t0) {
      return
    }
    const chosenTargets = buildHistoryTargets(
      historySources,
      availableCatalogs,
      selectedKeys
    )
    if (chosenTargets.length === 0) {
      setPickerOpen(true)
      return
    }
    void engine.fetchHistory(t0, t1, chosenTargets).catch(reportFetchError)
    // The query is the engine's now: its window, when it comes, shows here.
    commitStart()
    commitSpan()
  }

  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <HistoryTimePicker
        startEpoch={startEpoch}
        spanS={spanS}
        nowS={clock}
        offsetSeconds={offsetSeconds}
        tzLabel={tzLabel}
        onChangeStart={editStart}
        onChangeSpan={editSpan}
      />
      <HistoryStationPicker
        pickerOpen={pickerOpen}
        setPickerOpen={setPickerOpen}
        pickerMode={pickerMode}
        switchPickerMode={switchPickerMode}
        listProbing={listProbing}
        search={search}
        setSearch={setSearch}
        searchJumpTargets={searchJumpTargets}
        historySources={historySources}
        availableCatalogs={availableCatalogs}
        queryTimeRange={queryTimeRange}
        selectedKeys={selectedKeys}
        probeRefreshToken={probeRefreshToken}
        selectedStationCount={selectedStationCount}
        selectedSourceCount={selectedSourceCount}
        onRefresh={() => {
          setAvailableCatalogs(new Map())
          setProbeRefreshToken((n) => n + 1)
        }}
        selectAllAvailable={selectAllAvailable}
        clearAllStations={clearAllStations}
        toggleStation={toggleStation}
        batchSelectKeys={batchSelectKeys}
        toggleSourceAll={toggleSourceAll}
        mergeProbedResults={mergeProbedResults}
      />
      <Button
        data-ui="control"
        data-history-fetch
        size="sm"
        variant={history?.state === "ready" ? "outline" : "default"}
        disabled={
          loading ||
          !validStart ||
          selectedStationCount === 0 ||
          targets.length === 0
        }
        title={
          selectedStationCount === 0 || targets.length === 0
            ? t("history.stations_none")
            : undefined
        }
        className="h-[26px] shrink-0 gap-1.5 px-2.5 text-[12px] font-medium"
        onClick={submit}
      >
        {loading ? (
          <Spinner className="size-3.5" />
        ) : (
          <DownloadIcon className="size-3.5" />
        )}
        {loading
          ? (() => {
              const info = historyProgressDisplay(history?.progress, t)
              return info.percent !== null
                ? `${t("history.loading_short")} ${info.percent}%`
                : t("history.loading_short")
            })()
          : t("history.fetch")}
      </Button>
      {history?.state === "ready" ? (
        <span
          data-ui="label"
          data-history-summary
          className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
        >
          {fill(t("history.loaded_summary"), {
            channels: String(history.channels.length),
          })}
        </span>
      ) : history?.state === "error" && history.error ? (
        <span
          data-ui="label"
          data-history-error
          className="min-w-0 truncate text-[11px] text-danger"
          title={history.error}
        >
          {history.error}
        </span>
      ) : null}
      {history?.state === "ready" || history?.state === "error" ? (
        <HistoryReportChip report={history.report ?? null} />
      ) : null}
    </div>
  )
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Popover } from "@base-ui/react/popover"
import {
  CalendarClockIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  DownloadIcon,
} from "lucide-react"

import { TimeField, useTimeField } from "@/components/TimeField.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  EngineClient,
  GlobalStationEntry,
  HistorySourceCatalog,
  Station,
} from "@/engine/client.ts"
import { stationId } from "@/engine/nslc.ts"
import { reportToEngine } from "@/engine/report.ts"
import type { HistorySourceOption } from "@/engine/sources.ts"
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
  useEventActions,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import {
  loadReview,
  reviewDesk,
  scopeQuery,
  useDesk,
  type ReviewDesk,
  type ReviewRequest,
  type ScopeQuery,
} from "@/state/review.ts"
import type { OpenAction } from "@/state/workspace.ts"
import { epochToDateTimeParts } from "@/state/timeparse.ts"
import { formatSpan } from "@/wave/span.ts"
import { cn } from "cn"
import { HistoryReportChip } from "./HistoryReportChip.tsx"
import { HistoryStationPicker } from "./HistoryStationPicker.tsx"
import {
  buildHistoryTargets,
  historyStationKey,
  listedHistoryKeys,
} from "./historyTargets.ts"
import { MENU_POSITIONER } from "./menu.ts"

const HISTORY_SPANS: readonly { secs: number; key: string }[] = [
  { secs: 300, key: "history.span_5m" },
  { secs: 600, key: "history.span_10m" },
  { secs: 1800, key: "history.span_30m" },
  { secs: 3600, key: "history.span_1h" },
  { secs: 7200, key: "history.span_2h" },
  { secs: 21600, key: "history.span_6h" },
]

const QUICK_AGO: readonly { secs: number; key: string }[] = [
  { secs: 900, key: "history.ago_15m" },
  { secs: 1800, key: "history.ago_30m" },
  { secs: 3600, key: "history.ago_1h" },
  { secs: 10800, key: "history.ago_3h" },
  { secs: 43200, key: "history.ago_12h" },
  { secs: 86400, key: "history.ago_24h" },
]

const NUDGES: readonly { delta: number; label: string }[] = [
  { delta: -3600, label: "-1h" },
  { delta: -600, label: "-10m" },
  { delta: -60, label: "-1m" },
  { delta: 60, label: "+1m" },
  { delta: 600, label: "+10m" },
  { delta: 3600, label: "+1h" },
]

/** The span of `t0`–`t1` as the query shows it: whole seconds, at least 1. */
function rangeSpan(t0: number, t1: number): number {
  return Math.max(1, Math.round(t1 - t0))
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
 * Fetches a hand-off's scope (`query`) and opens its event once that fetch
 * settles (`loadReview`), with the desk's data scope naming the event. The
 * targets are the event's stations, else the user's selection (`selected`);
 * probed availability belongs to another window, so it is left out. False
 * when there is no target: nothing was fetched or opened.
 */
function fetchScope(
  engine: EngineClient,
  desk: ReviewDesk,
  open: (action: OpenAction) => void,
  sources: readonly HistorySourceOption[],
  selected: ReadonlySet<string>,
  query: ScopeQuery
): boolean {
  const keys = query.keys !== null ? new Set(query.keys) : selected
  const targets = buildHistoryTargets(sources, new Map(), keys)
  if (targets.length === 0) {
    return false
  }
  const { ref, t0, t1 } = query
  desk.setScope({
    kind: ref.kind,
    id: ref.id,
    t0,
    t1,
    stations: listedHistoryKeys(sources, keys).size,
  })
  void loadReview(engine, ref, open, {
    t0,
    t1,
    run: () => engine.fetchHistory(t0, t1, targets),
  }).catch(reportFetchError)
  return true
}

/**
 * The history query in the review desk's 資料 tab, one step under the other
 * (a time-first workflow):
 * 1. Pick start time & duration (`HistoryTimeRange`)
 * 2. Pick stations verified to have data in `[t0, t1]` (Map or List)
 * 3. Click Fetch
 * Each fetch it starts becomes the desk's data scope (`ReviewDesk.setScope`),
 * which the top bar's scope chip shows.
 */
export function HistoryQueryBar({
  initialT0,
  initialT1,
  review = null,
  onReviewed,
}: {
  initialT0: number | null
  initialT1: number | null
  /** An event handed to the review desk: its scope loads at once. */
  review?: ReviewRequest | null
  /** `review` was loaded: a query bar mounted later skips it. */
  onReviewed?: (seq: number) => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const engine = useEngine()
  const events = useEventActions()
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
      ? rangeSpan(initialT0, initialT1)
      : 600
  )
  const { edit: editStart, commit: commitStart } = start
  const { edit: editSpan, commit: commitSpan } = span
  // After a hand-off the query shows its scope (src/state/review.ts
  // `ScopeQuery`): the real range and the event's stations, until the user
  // changes the time, the span or the stations. The desk keeps it, so a
  // folded or remounted tab shows it too.
  const handoff = useDesk(engine, (state) => state.query)
  const startEpoch = handoff ? handoff.start : start.draft
  const spanS = handoff ? handoff.span : span.draft
  // The stations the query shows and fetches: the hand-off's, else the
  // stored selection.
  const shownKeys = useMemo(
    () => (handoff?.keys ? new Set(handoff.keys) : selectedKeys),
    [handoff, selectedKeys]
  )
  // The engine's clock comes after the first render, and the review desk
  // opens on 資料 at once: the last quarter hour starts when the clock does.
  const clockKnown = useSessionSelector((state) => state.now !== null)
  const startMissing = !start.dirty && !Number.isFinite(startEpoch)
  useEffect(() => {
    if (!clockKnown || !startMissing) {
      return
    }
    editStart(Math.floor((now() - 900) / 10) * 10)
    commitStart()
  }, [clockKnown, commitStart, editStart, now, startMissing])
  const loading = history?.state === "loading"
  const desk = reviewDesk(engine)
  const pickTime = useDesk(engine, (state) => state.pickTime)

  // The user changes the query: the hand-off's scope ends. Its range stays
  // as the query's own (start and span), and the stored selection shows
  // again unless the change is to the stations.
  const endHandoff = useCallback(() => {
    const current = desk.getState().query
    if (current === null) {
      return
    }
    desk.setQuery(null)
    editStart(current.start)
    commitStart()
    editSpan(current.span)
    commitSpan()
  }, [commitSpan, commitStart, desk, editSpan, editStart])
  // The same start or span again (Enter on an untouched field) is no change.
  const changeStart = useCallback(
    (epoch: number) => {
      if (desk.getState().query?.start === epoch) {
        return
      }
      endHandoff()
      editStart(epoch)
    },
    [desk, editStart, endHandoff]
  )
  const changeSpan = useCallback(
    (secs: number) => {
      if (desk.getState().query?.span === secs) {
        return
      }
      endHandoff()
      editSpan(secs)
    },
    [desk, editSpan, endHandoff]
  )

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

  // A catalogue row in the manual window sets the time window, the review
  // window around its time, and opens the station picker
  // (`qn:history-pick-time`, through the desk: src/shell/ReviewDesk.tsx).
  // It is the user's change: a hand-off's scope ends.
  useEffect(() => {
    // Read live: a second run of the same effect finds it applied.
    if (pickTime === null || desk.getState().pickTime?.seq !== pickTime.seq) {
      return
    }
    desk.pickTimeDone(pickTime.seq)
    desk.setQuery(null)
    editStart(Math.floor(pickTime.t0))
    editSpan(rangeSpan(pickTime.t0, pickTime.t1))
    setPickerOpen(true)
  }, [desk, editSpan, editStart, pickTime])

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
  // Waits for the engine's selection. Once per window (the desk's
  // `rangeDone`), however often this tab mounts.
  useEffect(() => {
    if (
      desk.getState().rangeDone ||
      initialT0 === null ||
      initialT1 === null ||
      !stationsReady
    ) {
      return
    }
    desk.rangeFetched()
    const chosenTargets = buildHistoryTargets(
      historySources,
      availableCatalogs,
      selectedKeys
    )
    if (chosenTargets.length > 0) {
      desk.setScope({
        kind: "query",
        t0: initialT0,
        t1: initialT1,
        stations: listedHistoryKeys(historySources, selectedKeys).size,
      })
      void engine
        .fetchHistory(initialT0, initialT1, chosenTargets)
        .catch(reportFetchError)
    } else {
      setPickerOpen(true)
    }
  }, [
    availableCatalogs,
    desk,
    engine,
    historySources,
    initialT0,
    initialT1,
    selectedKeys,
    stationsReady,
  ])

  // An event handed to the review desk (src/state/review.ts): its scope,
  // the review window around its origin time, is fetched at once, as the
  // opening window's range above is. Its picks' stations are a one-off
  // target list: the stored selection (`stations.history_selection`, shared
  // by every manual window) is never written. The query shows the scope,
  // its range and its stations, until the user changes it, so 撈取 fetches
  // the same scope again (`ScopeQuery`). Without pick stations the
  // selection is fetched, as a catalogue row leaves it. The event's own
  // picks and origin, an automatic event's or a saved one's, open once that
  // fetch settles (`loadReview`): a fetch that lands replaces the
  // workspace. Once per request; waits for the engine's selection. Without
  // a scope or a target, the station picker opens and the event opens at
  // once.
  const reviewedSeq = useRef(0)
  useEffect(() => {
    if (review === null || review.seq === reviewedSeq.current) {
      return
    }
    if (!stationsReady) {
      return
    }
    reviewedSeq.current = review.seq
    onReviewed?.(review.seq)
    const { ref } = review
    const query = scopeQuery(ref, historySources)
    desk.setQuery(query)
    if (query === null) {
      void loadReview(engine, ref, events.open, null)
      setPickerOpen(true)
      return
    }
    // The drafts hold the scope's range too: it stays when the query ends.
    editStart(query.start)
    commitStart()
    editSpan(query.span)
    commitSpan()
    if (
      !fetchScope(
        engine,
        desk,
        events.open,
        historySources,
        selectedKeys,
        query
      )
    ) {
      void loadReview(engine, ref, events.open, null)
      setPickerOpen(true)
    }
  }, [
    commitSpan,
    commitStart,
    desk,
    editSpan,
    editStart,
    engine,
    events,
    historySources,
    onReviewed,
    review,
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

  // A station edit is the user's change: it starts from the stations the
  // query shows (a hand-off's, while its scope shows) and becomes the
  // stored selection.
  function updateSelection(next: Set<string>) {
    endHandoff()
    updateStations({ history_selection: [...next] })
  }

  function toggleStation(key: string) {
    const next = new Set(shownKeys)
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
    const next = new Set(shownKeys)
    for (const k of keys) {
      next.add(k)
    }
    updateSelection(next)
  }

  function toggleSourceAll(sourceId: string, stations: Station[]) {
    const keys = stations.map((st) => historyStationKey(sourceId, st))
    const allChosen = keys.length > 0 && keys.every((k) => shownKeys.has(k))
    const next = new Set(shownKeys)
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
    const next = new Set(shownKeys)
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
    shownKeys
  )
  const selectedStationCount = listedHistoryKeys(historySources, shownKeys).size
  const selectedSourceCount = targets.length

  function submit() {
    // The hand-off's scope, unchanged: the same window and targets, and its
    // event opens again on the data, which replaces the workspace.
    if (handoff !== null) {
      if (
        !fetchScope(
          engine,
          desk,
          events.open,
          historySources,
          selectedKeys,
          handoff
        )
      ) {
        setPickerOpen(true)
      }
      return
    }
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
    desk.setScope({ kind: "query", t0, t1, stations: selectedStationCount })
    void engine.fetchHistory(t0, t1, chosenTargets).catch(reportFetchError)
    // The query is the engine's now: its window, when it comes, shows here.
    commitStart()
    commitSpan()
  }

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <HistoryTimeRange
        startEpoch={startEpoch}
        spanS={spanS}
        nowS={clock}
        offsetSeconds={offsetSeconds}
        tzLabel={tzLabel}
        onChangeStart={changeStart}
        onChangeSpan={changeSpan}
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
        selectedKeys={shownKeys}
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
        className="h-[calc(var(--control-h)+4px)] w-full gap-1.5 px-2.5 text-ui font-medium"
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
      {history?.state === "ready" ||
      (history?.state === "error" && history.error) ? (
        <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
          {history.state === "ready" ? (
            <span
              data-ui="label"
              data-history-summary
              className="min-w-0 truncate font-mono text-ui-sm text-muted-foreground"
            >
              {fill(t("history.loaded_summary"), {
                channels: String(history.channels.length),
              })}
            </span>
          ) : (
            <span
              data-ui="label"
              data-history-error
              className="min-w-0 text-ui-sm break-words text-danger"
              title={history.error ?? undefined}
            >
              {history.error}
            </span>
          )}
          <HistoryReportChip report={history.report ?? null} />
        </div>
      ) : history?.state === "error" ? (
        <HistoryReportChip report={history.report ?? null} />
      ) : null}
    </div>
  )
}

function shortStamp(epoch: number, offsetSeconds: number): string {
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  if (!parts) {
    return "—"
  }
  return `${parts.date.slice(5)} ${parts.time}`
}

function fullStamp(epoch: number, offsetSeconds: number): string {
  const parts = epochToDateTimeParts(epoch, offsetSeconds)
  if (!parts) {
    return "—"
  }
  return `${parts.date} ${parts.time}`
}

/**
 * The query's time window: `‹` `start · span ▾` `›`; the popover has
 * relative presets ("15 分前" …), the start time (`TimeField`: a stamp,
 * a clock time on the start's day, `-20m`, `now`), ±1 min / ±10 min / ±1 h
 * nudges and the span (5 分 … 6 小時).
 */
function HistoryTimeRange({
  startEpoch,
  spanS,
  nowS,
  offsetSeconds,
  tzLabel,
  onChangeStart,
  onChangeSpan,
}: {
  startEpoch: number
  spanS: number
  nowS: number
  offsetSeconds: number
  tzLabel: string
  onChangeStart: (epoch: number) => void
  onChangeSpan: (spanS: number) => void
}) {
  const { t } = useLocale()
  const [open, setOpen] = useState(false)

  const clampedStart = Math.min(startEpoch, nowS - 10)
  const endEpoch = Math.min(nowS, clampedStart + spanS)

  /** A start time, whole seconds, at most 10 s before now. */
  function applyEpoch(next: number) {
    if (!Number.isFinite(next)) {
      return
    }
    const maxAllowed = Math.max(0, Math.floor(nowS) - 10)
    onChangeStart(Math.min(Math.floor(next), maxAllowed))
  }

  // A listed span by its name; another one (a hand-off's scope, a range the
  // window opened on) as it is.
  const listedKey = HISTORY_SPANS.find((s) => s.secs === spanS)?.key
  const spanLabel = listedKey ? t(listedKey) : formatSpan(spanS, t)

  const stepBack = Math.max(60, Math.round(spanS / 2))
  const canStepForward = clampedStart + 10 < nowS - 10

  return (
    <div className="flex w-full min-w-0 items-center">
      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-history-time-prev
        title={t("history.time_step_prev")}
        onClick={() => applyEpoch(clampedStart - stepBack)}
        className="inline-flex h-[calc(var(--control-h)+4px)] w-6 shrink-0 cursor-pointer items-center justify-center rounded-l-[3px] border border-r-0 border-input bg-panel text-muted-foreground transition-colors hover:bg-raised hover:text-foreground"
      >
        <ChevronLeftIcon className="size-3.5" />
      </button>

      <Popover.Root open={open} onOpenChange={setOpen}>
        <Popover.Trigger
          data-ui="control"
          data-history-time-trigger
          title={`${fullStamp(clampedStart, offsetSeconds)} → ${fullStamp(endEpoch, offsetSeconds)} (${tzLabel})`}
          className={cn(
            "relative inline-flex h-[calc(var(--control-h)+4px)] min-w-0 flex-1 cursor-pointer items-center gap-1.5 border border-input bg-panel px-2 font-mono text-ui-sm text-foreground transition-colors outline-none hover:bg-raised focus-visible:z-10",
            FOCUS_RING
          )}
        >
          <CalendarClockIcon className="size-3 shrink-0 text-accent" />
          <span className="truncate tabular-nums">
            {shortStamp(clampedStart, offsetSeconds)}
          </span>
          <span className="text-dim">·</span>
          <span className="shrink-0 font-sans text-ui-sm text-muted-foreground">
            {spanLabel}
          </span>
          <span className="min-w-0 flex-1" />
          <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
        </Popover.Trigger>

        <Popover.Portal>
          <Popover.Positioner
            className={MENU_POSITIONER}
            side="right"
            align="start"
            sideOffset={12}
          >
            <Popover.Popup
              data-history-time-popover
              className="flex w-[22rem] flex-col gap-3 rounded-[4px] border bg-panel p-3 text-foreground shadow-lg outline-none"
            >
              {/* Quick relative presets */}
              <div className="flex flex-col gap-1.5">
                <span className="text-ui-sm font-medium text-foreground">
                  {t("history.time_quick")}
                </span>
                <div className="grid grid-cols-3 gap-1">
                  {QUICK_AGO.map((item) => (
                    <button
                      tabIndex={0}
                      key={item.secs}
                      type="button"
                      data-ui="control"
                      data-history-ago={item.secs}
                      onClick={() => {
                        // Align nicely to the nearest 10s for clean start timestamps.
                        const raw = Math.floor((nowS - item.secs) / 10) * 10
                        applyEpoch(raw)
                      }}
                      className="h-[calc(var(--control-h)+2px)] cursor-pointer rounded-[3px] border border-border/80 bg-background/60 px-2 text-ui-sm text-foreground transition-colors hover:border-accent/60 hover:bg-accent/10 hover:text-accent"
                    >
                      {t(item.key)}
                    </button>
                  ))}
                </div>
              </div>

              {/* The start time, typed, and the nudges */}
              <div className="flex flex-col gap-1.5 border-t pt-2.5">
                <HistoryStartField
                  start={clampedStart}
                  offsetSeconds={offsetSeconds}
                  onCommit={applyEpoch}
                />
                <div className="grid grid-cols-6 gap-1">
                  {NUDGES.map((n) => (
                    <button
                      tabIndex={0}
                      key={n.delta}
                      type="button"
                      data-ui="control"
                      onClick={() => applyEpoch(clampedStart + n.delta)}
                      className="h-[calc(var(--control-h)-2px)] cursor-pointer rounded-[2px] border border-border/70 bg-background/40 font-mono text-micro text-muted-foreground transition-colors hover:bg-raised hover:text-foreground"
                    >
                      {n.label}
                    </button>
                  ))}
                </div>
              </div>

              {/* Duration pills */}
              <div className="flex flex-col gap-1.5 border-t pt-2.5">
                <span className="text-ui-sm font-medium text-foreground">
                  {t("history.duration")}
                </span>
                <Segmented
                  aria-label={t("history.duration")}
                  value={
                    HISTORY_SPANS.some((opt) => opt.secs === spanS)
                      ? String(spanS)
                      : null
                  }
                  className="grid grid-cols-3 gap-1"
                >
                  {HISTORY_SPANS.map((opt) => (
                    <SegmentedItem
                      key={opt.secs}
                      value={String(opt.secs)}
                      plain
                      data-ui="control"
                      data-history-span-opt={opt.secs}
                      onClick={() => onChangeSpan(opt.secs)}
                      className={(pressed) =>
                        cn(
                          "h-[calc(var(--control-h)+2px)] cursor-pointer rounded-[3px] border px-2 text-ui-sm transition-colors",
                          pressed
                            ? "border-accent bg-accent/15 font-medium text-accent"
                            : "border-border/80 bg-background/60 text-muted-foreground hover:bg-raised hover:text-foreground"
                        )
                      }
                    >
                      {t(opt.key)}
                    </SegmentedItem>
                  ))}
                </Segmented>
              </div>

              {/* Window summary & close */}
              <div className="flex items-center justify-between gap-2 border-t pt-2">
                <span className="truncate font-mono text-micro text-muted-foreground tabular-nums">
                  {shortStamp(clampedStart, offsetSeconds)} →{" "}
                  {shortStamp(endEpoch, offsetSeconds)}
                </span>
                <Button
                  data-ui="control"
                  size="xs"
                  variant="default"
                  onClick={() => setOpen(false)}
                >
                  {t("action.close")}
                </Button>
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>

      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-history-time-next
        disabled={!canStepForward}
        title={t("history.time_step_next")}
        onClick={() => applyEpoch(clampedStart + stepBack)}
        className="inline-flex h-[calc(var(--control-h)+4px)] w-6 shrink-0 cursor-pointer items-center justify-center rounded-r-[3px] border border-l-0 border-input bg-panel text-muted-foreground transition-colors hover:bg-raised hover:text-foreground disabled:cursor-not-allowed disabled:opacity-40"
      >
        <ChevronRightIcon className="size-3.5" />
      </button>
    </div>
  )
}

/**
 * The start time as a `TimeField`, in the open popover. It follows the
 * start until the user types; a start that moves meanwhile (the clock, a
 * fetch) does not overwrite the typing. Enter or leaving it applies it.
 */
function HistoryStartField({
  start,
  offsetSeconds,
  onCommit,
}: {
  start: number
  offsetSeconds: number
  onCommit: (epoch: number) => void
}) {
  const { t } = useLocale()
  const now = useEngineNow()
  const field = useTimeField({
    value: start,
    offsetSeconds,
    now,
    onCommit: (epoch) => onCommit(epoch),
  })
  return <TimeField field={field} label={t("history.start_time")} />
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react"

import type { EngineClient } from "@/engine/client.ts"
import type {
  TsunamiCatalog,
  TsunamiDataView,
  TsunamiError,
  TsunamiRequest,
  TsunamiResolution,
  TsunamiRunView,
} from "@/engine/tsunami.ts"
import { attachConfigMirror } from "@/state/config.ts"
import { noticeHub } from "@/state/hub.ts"
import { FieldCache } from "./fieldCache.ts"
import { requestOf, type Draft } from "./form.ts"
import {
  closeTab,
  copyTab,
  firstTabs,
  isBusy,
  isEditable,
  openTab,
  patchTab,
  patchView,
  restoreRuns,
  runOf,
  withOutcome,
  type KnownRun,
  type ResultView,
  type Tab,
  type TabsState,
} from "./tabs.ts"

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/**
 * Why the engine refused to start `request`. The command says it in English
 * only; settling the same request says which field it is about.
 */
async function refusal(
  engine: EngineClient,
  request: TsunamiRequest,
  error: unknown
): Promise<TsunamiError> {
  const settled = await engine.tsunami.resolve(request).catch(() => null)
  return (
    settled?.error ?? { key: "start", what: null, message: errorMessage(error) }
  )
}

/** `runs` with what each was started with, without those closed meanwhile. */
async function knownRuns(
  engine: EngineClient,
  runs: readonly TsunamiRunView[]
): Promise<KnownRun[]> {
  const known = await Promise.all(
    runs.map(async ({ id }) => ({
      id,
      request: await engine.tsunami.request(id).catch(() => null),
    }))
  )
  return known.filter((run): run is KnownRun => run.request !== null)
}

type Change = (state: TabsState) => TabsState

/**
 * The tabs of the window, tied to the engine's runs: its notices, the outcome
 * of a run that is done, and the commands. The engine keeps the runs; the
 * page keeps the forms.
 */
export function useTsunami(
  engine: EngineClient,
  initial: TsunamiRequest | null
) {
  const [state, setState] = useState(() => firstTabs(initial))
  /** The tabs as they are now, also before the page has drawn a change. */
  const latest = useRef(state)
  const change = useCallback((apply: Change) => {
    latest.current = apply(latest.current)
    setState(latest.current)
  }, [])
  const [runs, setRuns] = useState<readonly TsunamiRunView[]>([])
  const [data, setData] = useState<TsunamiDataView | null>(null)
  const [catalog, setCatalog] = useState<TsunamiCatalog | null>(null)
  /** The window asks whether to close with runs going on. */
  const [closing, setClosing] = useState(false)
  /** The user wants the window closed. */
  const leaving = useRef(false)
  /** The starts that the engine has not answered. */
  const starts = useRef(new Set<Promise<void>>())
  const cache = useMemo(() => new FieldCache(engine.tsunami), [engine])

  /** Runs there before this page started one get their tabs back, once. */
  const restoring = useRef(false)
  /** Whether every run has its tab. */
  const [restored, setRestored] = useState(false)

  const byId = useMemo(() => new Map(runs.map((run) => [run.id, run])), [runs])
  /** How many simulations closing the window would stop; null: not known yet. */
  const busy = !restored
    ? null
    : state.tabs.filter((tab) => isBusy(tab, runOf(tab, byId))).length
  const busyNow = useRef(busy)
  busyNow.current = busy

  useEffect(() => {
    const hub = noticeHub(engine)
    const detachMirror = attachConfigMirror(hub)
    const detach = hub.listen((notice) => {
      if (notice.type === "tsunami") {
        if (!restoring.current) {
          restoring.current = true
          void knownRuns(engine, notice.runs).then((known) => {
            change((s) => restoreRuns(s, known))
            setRestored(true)
          })
        }
        setRuns(notice.runs)
        setData(notice.data)
      } else if (notice.type === "tsunami_tab") {
        change((s) => openTab(s, notice.request))
      } else if (notice.type === "close_requested") {
        // The last run may have ended since the shell asked.
        const ask = busyNow.current !== 0
        void engine.answerClose(ask ? null : true).catch(() => undefined)
        setClosing(ask)
      }
    })
    void hub.start().catch(() => undefined)
    return () => {
      detach()
      detachMirror()
    }
  }, [engine, change])

  useEffect(() => {
    let current = true
    engine.tsunami
      .catalog()
      .then((found) => {
        if (current) {
          setCatalog(found)
        }
      })
      .catch(() => undefined)
    return () => {
      current = false
    }
  }, [engine])

  // A run that is done says its outcome once; its tab keeps it.
  const asked = useRef(new Set<number>())
  useEffect(() => {
    for (const { key, run, outcome } of state.tabs) {
      if (
        run === null ||
        outcome !== null ||
        asked.current.has(run) ||
        byId.get(run)?.state !== "done"
      ) {
        continue
      }
      asked.current.add(run)
      engine.tsunami
        .outcome(run)
        .then((found) => change((s) => withOutcome(s, key, found)))
        .catch(() => undefined)
    }
  }, [engine, change, state.tabs, byId])

  const drop = useCallback(
    (run: number) => {
      cache.forget(run)
      void engine.tsunami.close(run).catch(() => undefined)
    },
    [cache, engine]
  )

  const start = useCallback(
    (key: number) => {
      const tab = latest.current.tabs.find((other) => other.key === key)
      if (tab === undefined || tab.starting) {
        return
      }
      if (!restoring.current) {
        restoring.current = true
        setRestored(true)
      }
      const { request } = requestOf(tab.draft)
      change((s) => patchTab(s, key, { starting: true, failure: null }))
      const begun = engine.tsunami
        .start(request)
        .then(({ id }) => {
          const there = latest.current.tabs.some((other) => other.key === key)
          if (!there || leaving.current) {
            drop(id)
            return
          }
          if (tab.run !== null) {
            drop(tab.run)
          }
          change((s) => patchTab(s, key, { run: id, starting: false }))
        })
        .catch(async (error: unknown) => {
          const failure = await refusal(engine, request, error)
          change((s) => patchTab(s, key, { starting: false, failure }))
        })
        .finally(() => starts.current.delete(begun))
      starts.current.add(begun)
    },
    [engine, change, drop]
  )

  const answerClosing = useCallback(
    (close: boolean) => {
      setClosing(false)
      leaving.current = close
      // The page ends with the window: a run on its way is closed before.
      void Promise.all(close ? starts.current : [])
        .then(() => engine.answerClose(close))
        .catch(() => undefined)
    },
    [engine]
  )

  // The last run ended while the window asked: it stays, with the result.
  useEffect(() => {
    if (closing && busy === 0) {
      answerClosing(false)
    }
  }, [closing, busy, answerClosing])

  return {
    state,
    runs,
    byId,
    data,
    catalog,
    cache,
    /** How many simulations the window's question is about; null: none is open. */
    closing: closing && busy !== 0 ? busy : null,
    start,
    cancel: useCallback(
      (run: number) => {
        void engine.tsunami.cancel(run).catch(() => undefined)
      },
      [engine]
    ),
    /** Closes a tab, and with it its run and its results. */
    close: useCallback(
      (key: number) => {
        const tab = latest.current.tabs.find((other) => other.key === key)
        if (tab != null && tab.run !== null) {
          drop(tab.run)
        }
        change((s) => closeTab(s, key))
      },
      [change, drop]
    ),
    answerClosing,
    add: useCallback(() => change((s) => openTab(s, null)), [change]),
    copy: useCallback(
      (key: number) => change((s) => copyTab(s, key)),
      [change]
    ),
    select: useCallback(
      (key: number) => change((s) => ({ ...s, active: key })),
      [change]
    ),
    edit: useCallback(
      (key: number, draft: Draft) =>
        change((s) => patchTab(s, key, { draft, failure: null })),
      [change]
    ),
    look: useCallback(
      (key: number, patch: Partial<ResultView>) =>
        change((s) => patchView(s, key, patch)),
      [change]
    ),
  }
}

const RESOLVE_DELAY_MS = 100

interface Answer {
  /** The request it is about, as text. */
  text: string
  resolution: TsunamiResolution
}

/**
 * What the blank fields of a tab will be: asked again shortly after each
 * change, when the world data arrives and when a run tells a model's speed.
 * While the form changes, the answer before stays until the next one is there.
 * A run has the answer to the very form it was started with, or none.
 */
export function useResolution(
  engine: EngineClient,
  tab: Tab,
  runs: readonly TsunamiRunView[],
  worldReady: boolean
) {
  const [known, setKnown] = useState<ReadonlyMap<number, Answer>>(new Map())
  const { request, invalid } = useMemo(() => requestOf(tab.draft), [tab.draft])
  const run = runs.find((other) => other.id === tab.run)
  const editable = isEditable(tab, run)
  // The outcome of a run says its values.
  const wanted = editable || tab.outcome === null
  const text = JSON.stringify(request)
  const done = runs.filter((other) => other.state === "done").length
  const first = !known.has(tab.key)
  const { key } = tab
  useEffect(() => {
    if (!wanted) {
      return undefined
    }
    let current = true
    const timer = window.setTimeout(
      () => {
        engine.tsunami
          .resolve(JSON.parse(text) as TsunamiRequest)
          .catch((error: unknown) => failedResolution(errorMessage(error)))
          .then((resolution) => {
            if (current) {
              setKnown((before) =>
                new Map(before).set(key, { text, resolution })
              )
            }
          })
      },
      first ? 0 : RESOLVE_DELAY_MS
    )
    return () => {
      current = false
      window.clearTimeout(timer)
    }
    // `first` only shortens the wait; its change is no reason to ask again.
    // oxlint-disable-next-line react-hooks/exhaustive-deps
  }, [engine, key, text, wanted, worldReady, done])
  const answer = known.get(key)
  const fits = answer !== undefined && (editable || answer.text === text)
  return { resolution: fits ? answer.resolution : null, invalid }
}

function failedResolution(message: string): TsunamiResolution {
  return {
    setup: null,
    error: { key: "", what: null, message },
    recommended: null,
    recommended_reason: "",
    cells: 0,
    steps: null,
    estimate_s: null,
    download_bytes: null,
  }
}

import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { ThemeProvider } from "@/components/theme-provider.tsx"
import { BridgeEngine } from "@/engine/bridge.ts"
import { MockEngine, type MockStoreSeed } from "@/engine/client.ts"
import { decodeFrame } from "@/engine/frame.ts"
import { mockEventRequest } from "@/engine/tsunamiMock.ts"
import { isLocale, type Locale } from "@/i18n/index.ts"
import { AnalysisWindow } from "@/shell/AnalysisWindow.tsx"
import { HelicorderWindow } from "@/shell/HelicorderWindow.tsx"
import { WorkspaceProvider } from "@/state/provider.tsx"
import type { WorkspaceState } from "@/state/workspace.ts"
import { TsunamiWindow } from "@/tsunami/TsunamiWindow.tsx"
import archiveUrl from "../e2e/fixtures/archive-3h.bin?url"
import liveUrl from "../e2e/fixtures/live-120s.bin?url"

const params = new URLSearchParams(location.search)
const theme = params.get("theme") === "light" ? "light" : "dark"
const requested = params.get("locale")
const locale: Locale = isLocale(requested) ? requested : "zh-TW"
const fixtureUrl = params.get("frame") === "3h" ? archiveUrl : liveUrl

if (params.has("readback")) {
  window.__QN_READBACK = true
}

// `?mode=manual` opens the manual (history / file) window's page.
const mode = params.get("mode") === "manual" ? "manual" : undefined

// `?mode=helicorder` opens the helicorder window's page the way src/main.tsx
// does; `&nslc=NET.STA.LOC.CHA` is its initial channel and `&source=manual`
// opens it from a manual window.
const helicorder = params.get("mode") === "helicorder"
const heliNslc = params.get("nslc")
const heliSource = params.get("source") === "manual" ? "manual" : "live"

// `?mode=analysis&nslc=NET.STA.LOC.CHA` opens an analysis window's page the
// way src/main.tsx does: no `WorkspaceProvider`. The mock has no analysis,
// so the page shows its error until a test stands one in.
const analysis = params.get("mode") === "analysis"

// `?mode=tsunami` opens the tsunami window's page over the mock's made-up sea;
// `&event` fills its first tab as an event with a moment tensor does.
const tsunami = params.get("mode") === "tsunami"

// `?rows=0` starts without wave rows; `?span=<s>` sets the window length and
// `?fixed` starts on a fixed window instead of live.
const initial: Partial<WorkspaceState> = {}
if (params.get("rows") === "0") {
  initial.rows = []
}
const span = Number(params.get("span"))
const width = Number.isFinite(span) && span >= 5 ? span : 300
if (params.has("span") || params.has("fixed")) {
  initial.window = params.has("fixed")
    ? { kind: "fixed", t0: 0, t1: width }
    : { kind: "live", span_s: width }
}

declare global {
  interface Window {
    __QN_ENGINE?: MockEngine | BridgeEngine
    __QN_EXPOSE_MAP?: boolean
  }
}

window.__QN_EXPOSE_MAP = true

const bridge = params.get("bridge")
// `?engine=opener` shares the engine of the page that opened this one, as
// the app's windows share one engine and settings store: a test's second
// window. That engine was set up by its own page, so nothing below runs
// for it here (it is another realm's MockEngine, not an instance of ours).
const opened =
  params.get("engine") === "opener"
    ? ((window.opener as Window | null)?.__QN_ENGINE ?? null)
    : null
const engine =
  opened ?? (bridge ? new BridgeEngine(bridge) : new MockEngine())
window.__QN_ENGINE = engine
/**
 * The app's settings store outlives its windows; the mock's lives in the
 * page. A test that wants a reload to find what the page stored sets
 * `sessionStorage["qn.e2e.keepStore"]` (e2e/helpers-prefs.ts), and the store
 * is kept in `sessionStorage` for the rest of the tab. A test that starts
 * from what an earlier session stored sets `sessionStorage["qn.e2e.seed"]`
 * (`seedStore`): a new store starts from it.
 */
const KEEP_STORE = "qn.e2e.keepStore"
const KEPT_STORE = "qn.e2e.store"
const STORE_SEED = "qn.e2e.seed"

if (engine instanceof MockEngine) {
  const kept =
    sessionStorage.getItem(KEEP_STORE) === "1"
      ? sessionStorage.getItem(KEPT_STORE)
      : null
  if (kept !== null) {
    engine.restoreStore(
      JSON.parse(kept) as Parameters<MockEngine["restoreStore"]>[0]
    )
  } else {
    // The page draws with the store's `general` (docs/STATE.md,
    // "Settings sections"): the URL's theme and language over the defaults. The
    // harness's own setup is not something the page sent.
    void engine.config({
      type: "set",
      section: "general",
      patch: { theme, locale },
    })
    engine.configCommands.length = 0
    const seed = sessionStorage.getItem(STORE_SEED)
    if (seed !== null) {
      engine.seedStore(JSON.parse(seed) as MockStoreSeed)
    }
  }
  // A manual window's engine edits its dataset and never the settings.
  engine.manual = mode === "manual" || (helicorder && heliSource === "manual")
  // The engine runs its startup steps from the store when it starts.
  engine.runStartupSteps()
  if (sessionStorage.getItem(KEEP_STORE) === "1") {
    const engineRef = engine
    engine.onStoreChange = () => {
      sessionStorage.setItem(
        KEPT_STORE,
        JSON.stringify(engineRef.storeSnapshot())
      )
    }
    engine.onStoreChange()
  }
  // The shell sends every page the retained settings view and responses
  // summary when it subscribes.
  engine.publishConfig()
  engine.publishResponses()
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider>
      {tsunami ? (
        <TsunamiWindow
          engine={engine}
          request={params.has("event") ? mockEventRequest() : null}
        />
      ) : analysis ? (
        <AnalysisWindow
          engine={engine}
          nslc={params.get("nslc") ?? ""}
          initialT0={null}
          initialT1={null}
        />
      ) : helicorder ? (
        <WorkspaceProvider engine={engine} mode="helicorder">
          <HelicorderWindow initialNslc={heliNslc} sourceMode={heliSource} />
        </WorkspaceProvider>
      ) : (
        <WorkspaceProvider engine={engine} mode={mode} initial={initial}>
          <App />
        </WorkspaceProvider>
      )}
    </ThemeProvider>
  </StrictMode>
)

if (engine instanceof MockEngine) {
  void fetch(fixtureUrl)
    .then((response) => response.arrayBuffer())
    .then((bytes) => {
      const frame = decodeFrame(bytes)
      engine.pushEvent({
        type: "status",
        source: "EarthScope",
        phase: "connected",
        detail: "",
      })
      engine.pushEvent({
        type: "stats",
        packets_per_s: 42,
        median_latency_s: 1.2,
        now: frame.now,
        ntp: { synced: true, offset_s: 0.002, server: "time.exptech.com.tw" },
        latency: [],
      })
      engine.pushFrame(bytes)
    })
}

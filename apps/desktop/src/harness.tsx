import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { ThemeProvider } from "@/components/theme-provider.tsx"
import { TimeZoneProvider } from "@/components/timezone-provider.tsx"
import { BridgeEngine } from "@/engine/bridge.ts"
import { MockEngine } from "@/engine/client.ts"
import { decodeFrame } from "@/engine/frame.ts"
import { isLocale, type Locale } from "@/i18n/index.ts"
import { HelicorderWindow } from "@/shell/HelicorderWindow.tsx"
import { WorkspaceProvider } from "@/state/provider.tsx"
import type { WorkspaceState } from "@/state/workspace.ts"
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
const engine = bridge ? new BridgeEngine(bridge) : new MockEngine()
window.__QN_ENGINE = engine
if (engine instanceof MockEngine) {
  // A manual window's engine edits its dataset and never the settings.
  engine.manual = mode === "manual" || (helicorder && heliSource === "manual")
  // The shell sends every page the retained settings view and responses
  // summary when it subscribes; the legacy import and the source startup
  // follow from the view.
  engine.publishConfig()
  engine.publishResponses()
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider defaultTheme={theme}>
      <TimeZoneProvider>
        {helicorder ? (
          <WorkspaceProvider engine={engine} mode="helicorder" locale={locale}>
            <HelicorderWindow initialNslc={heliNslc} sourceMode={heliSource} />
          </WorkspaceProvider>
        ) : (
          <WorkspaceProvider
            engine={engine}
            mode={mode}
            locale={locale}
            initial={initial}
          >
            <App />
          </WorkspaceProvider>
        )}
      </TimeZoneProvider>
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

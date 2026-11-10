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
import { HINT_DISMISSED_KEY } from "@/shell/hint.ts"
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

// Existing specs measure the plot. The hint test opts in with ?hint=1.
if (!params.has("hint")) {
  try {
    localStorage.setItem(HINT_DISMISSED_KEY, "1")
  } catch {
    // A blocked store just leaves the banner up.
  }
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

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider defaultTheme={theme}>
      <TimeZoneProvider>
        <App client={engine} locale={locale} />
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

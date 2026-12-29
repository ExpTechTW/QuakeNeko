import { Component, StrictMode, type ErrorInfo, type ReactNode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { ThemeProvider } from "@/components/theme-provider.tsx"
import { TauriEngine } from "@/engine/client.ts"
import { installErrorReporting, reportToEngine } from "@/engine/report.ts"
import type { TsunamiRequest } from "@/engine/tsunami.ts"
import { translate } from "@/i18n/index.ts"
import { AnalysisWindow } from "@/shell/AnalysisWindow.tsx"
import { HelicorderWindow } from "@/shell/HelicorderWindow.tsx"
import { LogWindow } from "@/shell/LogWindow.tsx"
import { attachConfigMirror, useGeneral } from "@/state/config.ts"
import { noticeHub } from "@/state/hub.ts"
import { WorkspaceProvider, type AppMode } from "@/state/provider.tsx"
import { TsunamiWindow } from "@/tsunami/TsunamiWindow.tsx"

installErrorReporting()

if (import.meta.hot) {
  import.meta.hot.on("vite:error", (payload) => {
    reportToEngine("error", `[vite:hmr] ${payload.err.message}`)
  })
}

/**
 * What a render error leaves on screen, in the engine's language (from the
 * boot cache until its view arrives): it sits outside every provider.
 */
function ErrorScreen({ message }: { message: string }) {
  const { locale } = useGeneral()
  return (
    <div className="flex h-svh flex-col items-center justify-center gap-3 bg-background p-6 text-center text-ui-lg text-foreground">
      <p className="font-medium">{translate(locale, "crash.title")}</p>
      <pre className="max-w-xl overflow-auto rounded border bg-panel p-3 text-left font-mono text-ui-sm text-muted-foreground">
        {message}
      </pre>
      <button
        type="button"
        tabIndex={0}
        className="rounded border bg-raised px-3 py-1 text-ui hover:bg-accent/20"
        onClick={() => window.location.reload()}
      >
        {translate(locale, "crash.reload")}
      </button>
    </div>
  )
}

class ErrorBoundary extends Component<
  { children: ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null }

  static getDerivedStateFromError(error: Error) {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    reportToEngine(
      "error",
      `[react] ${error.message}\n${error.stack ?? ""}\n${info.componentStack ?? ""}`
    )
  }

  render() {
    if (this.state.error) {
      return <ErrorScreen message={this.state.error.message} />
    }
    return this.props.children
  }
}

interface WindowParams {
  mode?: string | null
  tab?: string | null
  t0?: number | null
  t1?: number | null
  nslc?: string | null
  source?: string | null
  viewportId?: string | null
  /** What the tsunami window's first tab is filled with. */
  request?: TsunamiRequest | null
}

const injectedParams = (
  window as Window & { __QN_WINDOW_PARAMS__?: WindowParams }
).__QN_WINDOW_PARAMS__
const modeParam =
  injectedParams?.mode ??
  new URLSearchParams(window.location.search).get("mode")

if (modeParam === "log") {
  // The log window draws nothing of the engine's but its `general`: its
  // theme and language follow a change made in any window (docs/STATE.md,
  // "The first frame"), starting from the boot cache. It has no engine: the
  // shell sends it the live shell's notices.
  const hub = noticeHub(new TauriEngine())
  attachConfigMirror(hub)
  void hub.start().catch((error: unknown) => {
    reportToEngine("error", `log window: subscribe_events: ${String(error)}`)
  })
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <ThemeProvider>
          <LogWindow />
        </ThemeProvider>
      </ErrorBoundary>
    </StrictMode>
  )
} else if (modeParam === "analysis") {
  const engine = new TauriEngine()
  const targetNslc = injectedParams?.nslc ?? ""
  const initialT0 =
    typeof injectedParams?.t0 === "number" ? injectedParams.t0 : null
  const initialT1 =
    typeof injectedParams?.t1 === "number" ? injectedParams.t1 : null

  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <ThemeProvider>
          <AnalysisWindow
            engine={engine}
            nslc={targetNslc}
            initialT0={initialT0}
            initialT1={initialT1}
          />
        </ThemeProvider>
      </ErrorBoundary>
    </StrictMode>
  )
} else if (modeParam === "tsunami") {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <ThemeProvider>
          <TsunamiWindow
            engine={new TauriEngine()}
            request={injectedParams?.request ?? null}
          />
        </ThemeProvider>
      </ErrorBoundary>
    </StrictMode>
  )
} else if (modeParam === "helicorder") {
  const engine = new TauriEngine()
  const initialNslc = injectedParams?.nslc ?? null
  const sourceMode = injectedParams?.source === "manual" ? "manual" : "live"
  const viewportId = injectedParams?.viewportId ?? undefined

  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <ThemeProvider>
          <WorkspaceProvider engine={engine} mode="helicorder">
            <HelicorderWindow
              initialNslc={initialNslc}
              sourceMode={sourceMode}
              viewportId={viewportId}
            />
          </WorkspaceProvider>
        </ThemeProvider>
      </ErrorBoundary>
    </StrictMode>
  )
} else {
  const mode: AppMode =
    modeParam === "manual" || modeParam === "file" || modeParam === "history"
      ? "manual"
      : "live"

  const engine = new TauriEngine()

  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <ThemeProvider>
          <WorkspaceProvider engine={engine} mode={mode}>
            <App />
          </WorkspaceProvider>
        </ThemeProvider>
      </ErrorBoundary>
    </StrictMode>
  )
}

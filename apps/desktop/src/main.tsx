import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { ThemeProvider } from "@/components/theme-provider.tsx"
import { TimeZoneProvider } from "@/components/timezone-provider.tsx"
import { TauriEngine } from "@/engine/client.ts"
import { installErrorReporting } from "@/engine/report.ts"
import { WorkspaceProvider, type AppMode } from "@/state/provider.tsx"

installErrorReporting()

const modeParam = new URLSearchParams(window.location.search).get("mode")
const mode: AppMode =
  modeParam === "file"
    ? "file"
    : modeParam === "history"
      ? "history"
      : "live"

const engine = new TauriEngine()

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider defaultTheme="dark">
      <TimeZoneProvider>
        <WorkspaceProvider engine={engine} mode={mode}>
          <App />
        </WorkspaceProvider>
      </TimeZoneProvider>
    </ThemeProvider>
  </StrictMode>
)

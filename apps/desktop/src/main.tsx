import { StrictMode } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { ThemeProvider } from "@/components/theme-provider.tsx"
import { TimeZoneProvider } from "@/components/timezone-provider.tsx"
import { installErrorReporting } from "@/engine/report.ts"

installErrorReporting()

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ThemeProvider>
      <TimeZoneProvider>
        <App />
      </TimeZoneProvider>
    </ThemeProvider>
  </StrictMode>
)

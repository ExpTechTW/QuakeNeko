import { defineConfig } from "@playwright/test"

const testIgnore = [
  ...(process.env.MAP_SHOTS === "1" ? [] : ["**/map-shots.spec.ts"]),
  ...(process.env.QN_REAL ? [] : ["**/real/**"]),
]

export default defineConfig({
  testDir: "./e2e",
  testIgnore,
  fullyParallel: false,
  workers: 1,
  // Software WebGL makes click-heavy tests slow in headless Chromium.
  // Real EarthScope runs set QN_REAL and need the longer budget.
  timeout: process.env.QN_REAL ? 180_000 : 60_000,
  use: {
    browserName: process.env.QN_BROWSER === "webkit" ? "webkit" : "chromium",
    baseURL: "http://127.0.0.1:4173",
  },
  webServer: {
    command: "bun run dev --host 127.0.0.1 --port 4173",
    url: "http://127.0.0.1:4173/harness.html",
    reuseExistingServer: false,
    timeout: 30_000,
  },
})

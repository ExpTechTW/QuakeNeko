import { defineConfig } from "@playwright/test"

const testIgnore = [
  ...(process.env.MAP_SHOTS === "1" ? [] : ["**/map-shots.spec.ts"]),
  ...(process.env.QN_REAL ? [] : ["**/real/**"]),
]

// QN_E2E_SMOKE=1: the Phase B pilot subset — only the offline
// recorded-frame suite (fixtures/*.bin through the real decoder).
// Everything else in e2e/ stays out, including the rest of the
// recorded-frame-adjacent chart suites.
const smokeSubset = process.env.QN_E2E_SMOKE === "1"

// Agents and CI shards run suites side by side, each on its own port.
const port = Number(process.env.QN_E2E_PORT ?? 4173)

export default defineConfig({
  testDir: "./e2e",
  // testMatch alone confines the run to the recorded-frame suite.
  testIgnore: smokeSubset ? [] : testIgnore,
  testMatch: smokeSubset ? ["**/real-frames.spec.ts"] : undefined,
  fullyParallel: false,
  workers: 1,
  // Software WebGL makes click-heavy tests slow in headless Chromium.
  // Real EarthScope runs set QN_REAL and need the longer budget.
  timeout: process.env.QN_REAL ? 180_000 : 60_000,
  use: {
    browserName: process.env.QN_BROWSER === "webkit" ? "webkit" : "chromium",
    baseURL: `http://127.0.0.1:${port}`,
  },
  webServer: {
    command: `bun run dev --host 127.0.0.1 --port ${port} --strictPort`,
    env: { QN_E2E_PORT: String(port) },
    url: `http://127.0.0.1:${port}/harness.html`,
    reuseExistingServer: false,
    timeout: 30_000,
  },
})

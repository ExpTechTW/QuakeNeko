import { defineConfig } from "@playwright/test"

export default defineConfig({
  testDir: "./e2e",
  testIgnore: process.env.MAP_SHOTS === "1" ? [] : ["**/map-shots.spec.ts"],
  fullyParallel: false,
  workers: 1,
  // Software WebGL makes click-heavy tests slow in headless Chromium.
  timeout: 60_000,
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

import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vitest/config"

const host = process.env.TAURI_DEV_HOST
const e2ePort = process.env.QN_E2E_PORT

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: [
      { find: "@", replacement: resolve(import.meta.dirname, "./src") },
      // The bare `cn` import is `src/lib/cn.ts`: the package's merger taught
      // the semantic type sizes (`text-ui-sm` is a size, not a colour).
      // `cn/config`, which that module imports, still reaches the package.
      {
        find: /^cn$/,
        replacement: resolve(import.meta.dirname, "./src/lib/cn.ts"),
      },
    ],
  },
  optimizeDeps: {
    exclude: ["maplibre-gl"],
  },
  // Suites that run side by side, and the app's own dev server, would rewrite
  // each other's prebundled dependencies, and pages would stop loading.
  cacheDir: e2ePort ? `node_modules/.vite-e2e-${e2ePort}` : undefined,
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    fs: {
      allow: [resolve(import.meta.dirname, "../..")],
    },
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
    // `src/lib/tokens.ts` reads the colour tokens from the stylesheet's text
    // (`index.css?raw`); vitest blanks every other stylesheet.
    css: { include: [/\/src\/index\.css/] },
  },
})

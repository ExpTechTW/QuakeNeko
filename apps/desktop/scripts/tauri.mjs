import { spawn } from "node:child_process"
import path from "node:path"
import { fileURLToPath } from "node:url"

// Cargo is started from src-tauri, so a relative CARGO_TARGET_DIR would be
// resolved from there. Anchor it to this package instead.
const packageRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  ".."
)
const env = { ...process.env }
if (env.CARGO_TARGET_DIR && !path.isAbsolute(env.CARGO_TARGET_DIR)) {
  env.CARGO_TARGET_DIR = path.resolve(packageRoot, env.CARGO_TARGET_DIR)
}

const tauriBin = path.join(packageRoot, "node_modules", ".bin", "tauri")
const child = spawn(tauriBin, process.argv.slice(2), {
  cwd: packageRoot,
  env,
  stdio: "inherit",
})

child.on("error", (error) => {
  console.error(error)
  process.exit(1)
})

child.on("exit", (code, signal) => {
  if (signal) {
    process.exit(1)
  }
  process.exit(code ?? 1)
})

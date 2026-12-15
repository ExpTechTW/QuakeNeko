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

// GitHub Actions passes unset secrets as empty strings. Tauri 2.12+ treats an
// empty APPLE_CERTIFICATE="" as present and fails `security import -f pkcs12`,
// so strip unset signing/notarization variables before spawning the CLI.
const appleSigningVars = [
  "APPLE_CERTIFICATE",
  "APPLE_CERTIFICATE_PASSWORD",
  "APPLE_SIGNING_IDENTITY",
  "APPLE_ID",
  "APPLE_PASSWORD",
  "APPLE_TEAM_ID",
  "APPLE_API_KEY",
  "APPLE_API_ISSUER",
  "APPLE_API_KEY_PATH",
]
if (!env.APPLE_CERTIFICATE?.trim()) {
  for (const key of appleSigningVars) {
    delete env[key]
  }
} else {
  for (const key of appleSigningVars) {
    if (key !== "APPLE_CERTIFICATE_PASSWORD" && !env[key]?.trim()) {
      delete env[key]
    }
  }
}
for (const key of [
  "TAURI_SIGNING_PRIVATE_KEY",
  "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
]) {
  if (!env[key]?.trim()) {
    delete env[key]
  }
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

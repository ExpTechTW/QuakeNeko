import type { KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"

/** The NTP host the page saved before the engine kept it (docs/STATE.md P11). */
export const NTP_HOST_KEY = "ntp.server"

/**
 * The saved host, trimmed, or null (the built-in server) when nothing was
 * saved, it is empty, or it could never have been a host: it holds a space
 * or a scheme or path. The engine checks the rest.
 */
export function readNtpHost(storage: KeyValueStore | null): string | null {
  let stored: string | null
  try {
    stored = storage?.getItem(NTP_HOST_KEY) ?? null
  } catch {
    return null
  }
  const host = stored?.trim() ?? ""
  if (host === "" || /\s/.test(host) || host.includes("/")) {
    return null
  }
  return host
}

/** `ntp.server` → the `time` section (docs/STATE.md P11). */
const section: LegacySection = {
  section: "time",
  keys: [NTP_HOST_KEY],
  collect: (storage) => ({ ntp_server: readNtpHost(storage) }),
}

export default section

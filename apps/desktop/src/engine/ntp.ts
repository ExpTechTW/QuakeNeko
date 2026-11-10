export const NTP_HOST_KEY = "ntp.server"

const applied = new WeakSet<object>()

type Store = Pick<Storage, "getItem" | "setItem">

function browserStorage(): Store | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

/** The host the user last applied, or null when nothing was saved. */
export function readNtpHost(storage: Store | null = browserStorage()): string | null {
  if (!storage) {
    return null
  }
  try {
    const stored = storage.getItem(NTP_HOST_KEY)
    if (stored === null) {
      return null
    }
    const host = stored.trim()
    return host === "" ? null : host
  } catch {
    return null
  }
}

export function writeNtpHost(
  host: string,
  storage: Store | null = browserStorage()
): void {
  if (!storage) {
    return
  }
  try {
    storage.setItem(NTP_HOST_KEY, host)
  } catch {
    // The engine still received the host for this session.
  }
}

/** Applies a saved host once per engine. Does nothing when none was saved. */
export function applySavedNtpHost(engine: {
  setNtpServer(host: string): Promise<void>
}): void {
  if (applied.has(engine)) {
    return
  }
  applied.add(engine)
  const host = readNtpHost()
  if (!host) {
    return
  }
  void engine.setNtpServer(host)
}

export const HINT_DISMISSED_KEY = "hint.dismissed"

interface HintStore {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

function browserStorage(): HintStore | null {
  try {
    return localStorage
  } catch {
    return null
  }
}

/** True once the first-run hint has been dismissed. */
export function readHintDismissed(storage: HintStore | null = browserStorage()): boolean {
  try {
    return storage?.getItem(HINT_DISMISSED_KEY) === "1"
  } catch {
    return false
  }
}

/** Remembers the dismissal. A storage failure still lets the caller hide it. */
export function writeHintDismissed(storage: HintStore | null = browserStorage()): void {
  try {
    storage?.setItem(HINT_DISMISSED_KEY, "1")
  } catch {
    // The banner stays closed for this session.
  }
}

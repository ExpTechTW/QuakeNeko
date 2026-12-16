import type { AvailableServerStation, EngineClient } from "@/engine/client.ts"
import { normalizeNslcKey } from "@/engine/nslc.ts"
import type { NoticeHub } from "../hub.ts"
import { readLayout, type KeyValueStore } from "../workspace.ts"
import type { LegacySection } from "./index.ts"
import {
  legacyStorage,
  readLegacyWorkspace,
  WORKSPACE_STORAGE_KEY,
} from "./storage.ts"

/**
 * The pins the page kept before the engine owned them (docs/STATE.md P10):
 * channels the user subscribed to by hand, `NET.STA.LOC.CHA` keys.
 */
export const SUBSCRIPTIONS_STORAGE_KEY = "qn.subscribed.v1"

/**
 * The keys of `qn.subscribed.v1`, sorted and de-duplicated. Null when the
 * key was never written (the rows then say what to subscribe, see
 * `connectRowInference`), or cannot be read.
 */
export function readSavedSubscriptions(
  storage: Pick<Storage, "getItem"> | null
): string[] | null {
  if (!storage) {
    return null
  }
  try {
    const raw = storage.getItem(SUBSCRIPTIONS_STORAGE_KEY)
    if (raw === null) {
      return null
    }
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) {
      return []
    }
    const set = new Set<string>()
    for (const item of parsed) {
      if (typeof item === "string") {
        const key = normalizeNslcKey(item)
        if (key) {
          set.add(key)
        }
      }
    }
    return [...set].sort()
  } catch {
    return null
  }
}

/**
 * Writes `qn.subscribed.v1`. Only the row inference does, once, so it
 * never runs again; the engine keeps the pins.
 */
export function writeSavedSubscriptions(
  nslcs: readonly string[],
  storage: Pick<Storage, "setItem"> | null
): void {
  if (!storage) {
    return
  }
  const set = new Set<string>()
  for (const item of nslcs) {
    const key = normalizeNslcKey(item)
    if (key) {
      set.add(key)
    }
  }
  try {
    storage.setItem(SUBSCRIPTIONS_STORAGE_KEY, JSON.stringify([...set].sort()))
  } catch {
    // Ignore quota / private-mode storage errors.
  }
}

/**
 * A pin as the engine stores it: every part trimmed and upper-cased, an
 * empty location as `--`. Null for text the engine would refuse (not four
 * parts, or no station or channel), which would refuse the whole section.
 */
export function storedPin(raw: string): string | null {
  const parts = raw.trim().split(".")
  if (parts.length !== 4) {
    return null
  }
  const [net = "", sta = "", loc = "", cha = ""] = parts.map((part) =>
    part.trim().toUpperCase()
  )
  if (sta === "" || cha === "") {
    return null
  }
  return [net, sta, loc === "" ? "--" : loc, cha].join(".")
}

/** The pins of `qn.subscribed.v1` as stored pins, or null when it was never written. */
export function legacyPins(storage: KeyValueStore | null): string[] | null {
  const saved = readSavedSubscriptions(storage)
  if (saved === null) {
    return null
  }
  const pins = new Set<string>()
  for (const key of saved) {
    const pin = storedPin(key)
    if (pin) {
      pins.add(pin)
    }
  }
  return [...pins].sort()
}

/**
 * Matches persisted waveform rows (such as vertical channels `JP.YOJ..BHZ`)
 * against the server's advertised stations and returns all real channels of the
 * matching `(net, sta, loc, band)` for any station not yet subscribed, so
 * legacy persisted rows automatically restore full 3-component live streaming.
 */
export function inferSubscriptionsFromRows(
  rowNslcs: readonly string[],
  available: readonly Pick<
    AvailableServerStation,
    "net" | "sta" | "channels" | "subscribed"
  >[]
): string[] {
  if (rowNslcs.length === 0 || available.length === 0) {
    return []
  }
  const byStation = new Map<
    string,
    { channels: readonly string[]; subscribed: boolean }
  >()
  for (const st of available) {
    byStation.set(`${st.net}.${st.sta}`, st)
  }
  const out = new Set<string>()
  for (const raw of rowNslcs) {
    const key = normalizeNslcKey(raw)
    if (!key) {
      continue
    }
    const [net = "", sta = "", loc = "", cha = ""] = key.split(".")
    const st = byStation.get(`${net}.${sta}`)
    if (!st || st.subscribed) {
      continue
    }
    const band = cha.slice(0, 2).toUpperCase()
    let matchedAny = false
    for (const chRaw of st.channels) {
      const chKey = normalizeNslcKey(chRaw)
      if (!chKey) {
        continue
      }
      const [, , chLoc = "", chCha = ""] = chKey.split(".")
      if (chLoc === loc && chCha.slice(0, 2).toUpperCase() === band) {
        out.add(chKey)
        matchedAny = true
      }
    }
    if (!matchedAny) {
      for (const chRaw of st.channels) {
        const chKey = normalizeNslcKey(chRaw)
        if (chKey === key) {
          out.add(chKey)
        }
      }
    }
  }
  return [...out].sort()
}

/**
 * True while the row inference is still owed: `qn.subscribed.v1` was never
 * written and the old rows are there to match (`connectRowInference`).
 */
export function rowInferenceOwed(storage: KeyValueStore | null): boolean {
  return (
    readSavedSubscriptions(storage) === null &&
    readLegacyWorkspace(storage) !== null
  )
}

/**
 * `qn.subscribed.v1` → the `subscriptions` section. A missing key sends
 * nothing (the engine keeps its empty defaults); its rows are matched
 * later, once the server lists its stations (`connectRowInference`). The
 * keys stay until then: deleting `qn.subscribed.v1` while the rows are kept
 * would run the inference again.
 */
const section: LegacySection = {
  section: "subscriptions",
  keys: [SUBSCRIPTIONS_STORAGE_KEY, WORKSPACE_STORAGE_KEY],
  collect: (storage) => {
    const pinned = legacyPins(storage)
    return pinned ? { pinned, unpinned: [] } : {}
  },
  settled: (storage) => !rowInferenceOwed(storage),
}

export default section

/** Engines this webview matched its rows against. */
const inferred = new WeakSet<EngineClient>()

/**
 * The one-time inference for a page that never wrote `qn.subscribed.v1`:
 * once the live engine's server lists its stations, the persisted wave
 * rows (`qn.workspace.v2`) of stations no source subscribes to become
 * subscriptions, which the engine pins. The key is then written, so it runs
 * once. Without the old rows (none were saved, or the cleanup deleted them)
 * there is nothing to match. Live window only; the engine sends its own
 * pins at startup.
 */
export function connectRowInference(
  hub: NoticeHub,
  storage: () => KeyValueStore | null = legacyStorage
): () => void {
  const engine = hub.engine
  let stopped = false
  const stop = hub.listen((notice) => {
    if (
      notice.type !== "sources" ||
      inferred.has(engine) ||
      !notice.sources.some((s) => (s.available_stations ?? 0) > 0)
    ) {
      return
    }
    const store = storage()
    if (!rowInferenceOwed(store)) {
      return
    }
    inferred.add(engine)
    void engine
      .listAvailableStations()
      .then((available) => {
        if (stopped || available.length === 0) {
          return undefined
        }
        const rows = readLayout(readLegacyWorkspace(store)).rows.map(
          (row) => row.nslc
        )
        const pins = inferSubscriptionsFromRows(rows, available)
        writeSavedSubscriptions(pins, store)
        return pins.length > 0 ? engine.subscribeChannels(pins) : undefined
      })
      .catch(() => {
        inferred.delete(engine)
      })
  })
  return () => {
    stopped = true
    stop()
  }
}

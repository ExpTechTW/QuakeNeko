import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import { fromSection } from "../sections.ts"
import { defaultLayout, readLayout, type KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as STORAGE_KEY } from "./storage.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, { readLegacyLayout } from "./workspace.section.ts"

/** A legacy `localStorage` fixture of the engine's port of these readers. */
function fixture(name: string): KeyValueStore {
  const text = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../../crates/qn-engine/tests/fixtures/settings/legacy",
      name
    ),
    "utf8"
  )
  const items = JSON.parse(text) as Record<string, string>
  return { getItem: (key) => items[key] ?? null, setItem: () => {} }
}

function withWorkspace(text: string): KeyValueStore {
  return {
    getItem: (key) => (key === STORAGE_KEY ? text : null),
    setItem: () => {},
  }
}

/** A `qn.workspace.v2` payload as builds before P18 saved it, `top` and all. */
const OLD_PAYLOAD = {
  rows: [
    { nslc: "TW.NACB..BHZ", kind: "spectrogram" },
    { nslc: "TW.SSLB..BHZ", kind: "wave" },
  ],
  liveSpan: 300,
  filter: { kind: "bandpass", low_hz: 1, high_hz: 10 },
  lastFilter: { kind: "highpass", low_hz: 2 },
  top: { tab: "map", collapsed: false, fraction: 0.5 },
  left: { tab: "channels", collapsed: true },
  eventPanel: {
    tab: "event",
    collapsed: false,
    open: { events: true, picks: false, locate: true, magnitude: true },
  },
  heli: {
    nslc: "TW.NACB..BHZ",
    follow: false,
    line_s: 600,
    span_h: 6,
    filter: { kind: "none" },
    kind: "spectrogram",
  },
  map: {
    base: "terrain",
    showCatalog: true,
    showLabels: false,
    showCircles: true,
  },
  prefs: { method: "sta_lta", runInBackground: false, startupSpanS: 1800 },
  autoSeen: { "20261214031207.42": 3 },
}

it("imports an old qn.workspace.v2 payload as the workspace section, without the dead slices", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = withWorkspace(JSON.stringify(OLD_PAYLOAD))
  const sent = legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  const workspace = sent.find((entry) => entry.section === "workspace")
  expect(workspace?.data).toEqual({
    rows: OLD_PAYLOAD.rows,
    live_span_s: 300,
    filter: OLD_PAYLOAD.filter,
    last_filter: OLD_PAYLOAD.lastFilter,
    left: OLD_PAYLOAD.left,
    event_panel: OLD_PAYLOAD.eventPanel,
    heli: OLD_PAYLOAD.heli,
    auto_seen: OLD_PAYLOAD.autoSeen,
  })
  // What the main window then reads back is the layout it showed.
  expect(readLayout(fromSection("workspace", workspace?.data ?? {}))).toEqual(
    readLegacyLayout(storage)
  )
})

it("matches the engine's port on its fixtures", () => {
  // crates/qn-engine/tests/config.rs: the_all_keys_fixture_imports_into_every_section
  const doc = section.collect(fixture("all-keys.json"))
  expect(Object.keys(doc).sort()).toEqual([
    "auto_seen",
    "event_panel",
    "filter",
    "heli",
    "last_filter",
    "left",
    "live_span_s",
    "rows",
  ])
  expect(doc.live_span_s).toBe(900)
  expect(doc.rows).toHaveLength(5)
  expect(doc.auto_seen).toMatchObject({ "20261214031207.42": 3 })
  // broken_legacy_values_fall_back_field_by_field: the engine copies the
  // broken object for the page to repair; the page sends it repaired.
  const repaired = section.collect(fixture("invalid-values.json"))
  expect(fromSection("workspace", repaired)).toEqual(defaultLayout())
  expect(section.collect(fixture("empty.json"))).toEqual(repaired)
})

it("has no layout for a missing or broken payload", () => {
  expect(readLegacyLayout(null)).toBeNull()
  expect(readLegacyLayout(withWorkspace("{broken"))).toBeNull()
  expect(readLegacyLayout(withWorkspace("[]"))).toBeNull()
  expect(readLegacyLayout(withWorkspace("{}"))).toEqual(defaultLayout())
})

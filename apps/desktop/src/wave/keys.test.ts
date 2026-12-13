import { expect, it } from "vitest"

import { waveKeyAction } from "./keys.ts"

function key(
  value: string,
  mods: Partial<{
    meta: boolean
    ctrl: boolean
    shift: boolean
    alt: boolean
  }> = {}
) {
  return waveKeyAction({
    key: value,
    metaKey: mods.meta ?? false,
    ctrlKey: mods.ctrl ?? false,
    shiftKey: mods.shift ?? false,
    altKey: mods.alt ?? false,
  })
}

it("maps the wave pane's navigation keys", () => {
  expect(key("ArrowLeft")).toEqual({ kind: "pan", fraction: -0.2 })
  expect(key("ArrowRight")).toEqual({ kind: "pan", fraction: 0.2 })
  expect(key("=")).toEqual({ kind: "zoom", factor: 0.5 })
  expect(key("+", { shift: true })).toEqual({ kind: "zoom", factor: 0.5 })
  expect(key("-")).toEqual({ kind: "zoom", factor: 2 })
  expect(key("End")).toEqual({ kind: "live" })
  expect(key("Escape")).toEqual({ kind: "escape" })
})

it("keeps Esc the escape chain while ⌥ or ⌘ is held (an ⌥-drag pan)", () => {
  expect(key("Escape", { alt: true })).toEqual({ kind: "escape" })
  expect(key("Escape", { alt: true, shift: true })).toEqual({ kind: "escape" })
  expect(key("Escape", { meta: true })).toEqual({ kind: "escape" })
  expect(key("ArrowLeft", { alt: true })).toBeNull()
})

it("makes Backspace history back, never a delete", () => {
  expect(key("Backspace")).toEqual({ kind: "back" })
  expect(key("x")).toEqual({ kind: "delete" })
  expect(key("X", { shift: true })).toEqual({ kind: "delete" })
  expect(key("Delete")).toEqual({ kind: "delete" })
})

it("uses Swarm's view keys, keeping S for pick-S", () => {
  expect(key("w")).toEqual({ kind: "view", rowKind: "wave" })
  expect(key(",")).toEqual({ kind: "view", rowKind: "wave" })
  expect(key(".")).toEqual({ kind: "view", rowKind: "spectra" })
  expect(key("g")).toEqual({ kind: "view", rowKind: "spectrogram" })
  expect(key("/")).toEqual({ kind: "view", rowKind: "spectrogram" })
  expect(key("O", { shift: true })).toEqual({
    kind: "view",
    rowKind: "particle_motion",
  })
  expect(key(";")).toEqual({ kind: "view", rowKind: "particle_motion" })
  expect(key("s")).toEqual({ kind: "place", phase: "S" })
  expect(key("p")).toEqual({ kind: "place", phase: "P" })
  expect(key("f")).toEqual({ kind: "filter" })
})

it("edits the highlighted pick with C D N, 0 to 4, A and U", () => {
  expect(key("c")).toEqual({ kind: "polarity", polarity: "Up" })
  expect(key("C", { shift: true })).toEqual({
    kind: "polarity",
    polarity: "Up",
  })
  expect(key("a")).toEqual({ kind: "associate" })
  expect(key("A", { shift: true })).toEqual({ kind: "associate" })
  expect(key("u")).toEqual({ kind: "unassociate" })
  expect(key("d")).toEqual({ kind: "polarity", polarity: "Down" })
  expect(key("n")).toEqual({ kind: "polarity", polarity: "Unknown" })
  expect(key("0")).toEqual({ kind: "weight", weight: 0 })
  expect(key("4")).toEqual({ kind: "weight", weight: 4 })
  expect(key("5")).toBeNull()
  expect(key("[")).toEqual({ kind: "nudge", deltaS: -0.05 })
  expect(key("]")).toEqual({ kind: "nudge", deltaS: 0.05 })
  expect(key("{", { shift: true })).toEqual({ kind: "nudge", deltaS: -0.2 })
  expect(key("}", { shift: true })).toEqual({ kind: "nudge", deltaS: 0.2 })
})

it("selects rows with the arrows and ⌘A, and leaves other modified keys alone", () => {
  expect(key("ArrowUp")).toEqual({ kind: "select", step: -1 })
  expect(key("ArrowDown")).toEqual({ kind: "select", step: 1 })
  expect(key("a", { meta: true })).toEqual({ kind: "select_all" })
  expect(key("a", { ctrl: true })).toEqual({ kind: "select_all" })
  expect(key("a", { meta: true, shift: true })).toBeNull()
  expect(key("z", { meta: true })).toBeNull()
  expect(key("p", { alt: true })).toBeNull()
  expect(key("a", { alt: true })).toBeNull()
  expect(key("F5")).toBeNull()
})

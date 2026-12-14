import { describe, expect, it } from "vitest"

import { waveKeyAction } from "@/wave/keys.ts"
import {
  BINDINGS,
  KEYBINDINGS_STORAGE_KEY,
  activeCombos,
  findConflict,
  formatBinding,
  formatCombo,
  matchesCombo,
  readKeybindingOverrides,
  recordCombo,
  writeKeybindingOverrides,
  type KeybindingOverrides,
} from "./keybindings.ts"
import { globalKeyOf, type KeyLike } from "./keys.ts"

function key(value: string, mods: Partial<KeyLike> = {}): KeyLike {
  return {
    key: value,
    metaKey: false,
    ctrlKey: false,
    shiftKey: false,
    altKey: false,
    ...mods,
  }
}

function memoryStorage() {
  const map = new Map<string, string>()
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, v)
    },
    removeItem: (k: string) => {
      map.delete(k)
    },
  }
}

describe("recordCombo & matchesCombo", () => {
  it("normalises recorded keys and ignores modifier-only or Escape", () => {
    expect(recordCombo(key("Shift", { shiftKey: true }))).toBeNull()
    expect(recordCombo(key("Meta", { metaKey: true }))).toBeNull()
    expect(recordCombo(key("Escape"))).toBeNull()

    expect(recordCombo(key("J", { metaKey: true, shiftKey: true }))).toEqual({
      key: "j",
      mod: true,
      shift: true,
    })
    expect(recordCombo(key("?", { shiftKey: true }))).toEqual({ key: "?" })
    expect(recordCombo(key("F2"))).toEqual({ key: "F2" })
    expect(recordCombo(key("Spacebar", { altKey: true }))).toEqual({
      key: " ",
      alt: true,
    })
  })

  it("matches exact custom combos and formats keycaps for macOS and Windows", () => {
    const combo = recordCombo(key("K", { metaKey: true, altKey: true }))!
    expect(matchesCombo(key("k", { metaKey: true, altKey: true }), combo)).toBe(
      true
    )
    expect(matchesCombo(key("k", { ctrlKey: true, altKey: true }), combo)).toBe(
      true
    )
    expect(matchesCombo(key("k", { metaKey: true }), combo)).toBe(false)
    expect(formatCombo(combo, true)).toBe("⌥⌘K")
    expect(formatCombo(combo, false)).toBe("Alt+Ctrl+K")
  })
})

describe("custom overrides & conflict detection", () => {
  it("applies custom bindings to globalKeyOf and waveKeyAction", () => {
    const overrides: KeybindingOverrides = {
      "global.goto": { key: "j", mod: true },
      "wave.pick_p": { key: "q" },
    }
    expect(globalKeyOf(key("g", { metaKey: true }), overrides)).toBeNull()
    expect(globalKeyOf(key("j", { metaKey: true }), overrides)).toBe("goto")
    expect(formatBinding("global.goto", true, overrides)).toBe("⌘J")

    expect(waveKeyAction(key("p"), overrides)).toBeNull()
    expect(waveKeyAction(key("q"), overrides)).toEqual({
      kind: "place",
      phase: "P",
    })
    // Custom recorded letter enforces shift strictly
    expect(waveKeyAction(key("Q", { shiftKey: true }), overrides)).toBeNull()
  })

  it("detects same-scope and global conflicts while allowing wave/heli sharing", () => {
    const overrides: KeybindingOverrides = {}
    // ArrowLeft is shared between wave and helicorder, so wave.pan_left <-> heli.scroll_left do not conflict
    expect(findConflict("wave.pan_left", { key: "ArrowLeft" }, overrides)).toBeNull()
    // Same-pane conflict: assigning 's' to wave.pick_p collides with wave.pick_s
    expect(findConflict("wave.pick_p", { key: "s" }, overrides)?.id).toBe(
      "wave.pick_s"
    )
    // Global conflict: assigning Mod+S to wave.filter collides with global.save
    expect(
      findConflict("wave.filter", { key: "s", mod: true }, overrides)?.id
    ).toBe("global.save")
    // Once global.save is moved elsewhere, Mod+S is free
    expect(
      findConflict("wave.filter", { key: "s", mod: true }, {
        "global.save": { key: "s", mod: true, shift: true },
      })
    ).toBeNull()
  })

  it("round-trips overrides through storage and ignores corrupt entries", () => {
    const store = memoryStorage()
    const overrides: KeybindingOverrides = {
      "global.settings": { key: "F9" },
      "wave.filter": { key: "b", shift: true },
    }
    writeKeybindingOverrides(overrides, store)
    expect(readKeybindingOverrides(store)).toEqual(overrides)

    // Clearing removes storage key cleanly
    writeKeybindingOverrides({}, store)
    expect(store.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull()
    expect(readKeybindingOverrides(store)).toEqual({})

    // Corrupt / unknown entries are silently skipped
    store.setItem(
      KEYBINDINGS_STORAGE_KEY,
      JSON.stringify({
        "unknown.id": { key: "x" },
        "global.save": { key: "Escape" },
        "global.goto": { key: "j", mod: true },
      })
    )
    expect(readKeybindingOverrides(store)).toEqual({
      "global.goto": { key: "j", mod: true },
    })
    expect(activeCombos("global.save", {})).toHaveLength(1)
    expect(BINDINGS.every((b) => b.label.startsWith("keys."))).toBe(true)
  })
})

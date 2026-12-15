import { describe, expect, it } from "vitest"

import { defaultConfigView, MockEngine } from "@/engine/client.ts"
import { waveKeyAction } from "@/wave/keys.ts"
import { attachConfigMirror, ConfigMirror } from "./config.ts"
import { NoticeHub } from "./hub.ts"
import {
  BINDINGS,
  activeCombos,
  cleanOverrides,
  findConflict,
  formatBinding,
  formatCombo,
  getKeybindingOverrides,
  keybindingActions,
  matchesCombo,
  overridesOf,
  recordCombo,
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

  it("drops unknown ids and invalid combinations", () => {
    expect(
      cleanOverrides({
        "unknown.id": { key: "x" },
        "global.save": { key: "Escape" },
        "global.undo": { key: "z", mod: "yes" },
        "global.goto": { key: "j", mod: true, shift: false, extra: 1 },
      })
    ).toEqual({ "global.goto": { key: "j", mod: true } })
    expect(cleanOverrides(null)).toEqual({})
    expect(cleanOverrides(["global.goto"])).toEqual({})
    expect(activeCombos("global.save", {})).toHaveLength(1)
    expect(BINDINGS.every((b) => b.label.startsWith("keys."))).toBe(true)
  })
})

describe("the keybindings section (docs/STATE.md P18)", () => {
  it("reads the stored section and keeps its object until it changes", () => {
    const section = {
      overrides: {
        "wave.filter": { key: "b", shift: true },
        "wave.zoom_in": { key: "=", mod: true, any_shift: true },
        "no.such": { key: "x" },
      },
    } as unknown as ReturnType<typeof defaultConfigView>["keybindings"]
    const page = overridesOf(section)
    expect(page).toEqual({
      "wave.filter": { key: "b", shift: true },
      "wave.zoom_in": { key: "=", mod: true },
    })
    expect(overridesOf(section)).toBe(page)
    expect(overridesOf(defaultConfigView().keybindings)).toEqual({})
  })

  it("stores a change for every window; the sole default clears it", async () => {
    const engine = new MockEngine()
    const mine = new ConfigMirror(() => null)
    const other = new ConfigMirror(() => null)
    attachConfigMirror(new NoticeHub(engine), mine)
    const otherHub = new NoticeHub(engine)
    attachConfigMirror(otherHub, other)
    engine.publishConfig()
    await otherHub.start()
    const actions = keybindingActions(engine, mine)

    await actions.set("wave.filter", { key: "b", shift: true })
    await actions.set("global.goto", { key: "j", mod: true })
    const sets = () =>
      engine.configCommands.flatMap((cmd) =>
        cmd.type === "set" && cmd.section === "keybindings" ? [cmd.patch] : []
      )
    expect(sets()).toEqual([
      { overrides: { "wave.filter": { key: "b", shift: true } } },
      {
        overrides: {
          "wave.filter": { key: "b", shift: true },
          "global.goto": { key: "j", mod: true },
        },
      },
    ])
    // Another window sees the overrides in its own mirror.
    const expected: KeybindingOverrides = {
      "wave.filter": { key: "b", shift: true },
      "global.goto": { key: "j", mod: true },
    }
    expect(getKeybindingOverrides(other)).toEqual(expected)

    // Setting what is already set sends nothing; the sole default clears.
    await actions.set("wave.filter", { key: "b", shift: true })
    expect(sets()).toHaveLength(2)
    await actions.set("wave.filter", { key: "f", anyShift: true })
    expect(getKeybindingOverrides(other)).toEqual({
      "global.goto": { key: "j", mod: true },
    })
    await actions.reset("global.goto")
    expect(getKeybindingOverrides(other)).toEqual({})
    await actions.reset("global.goto")
    await actions.resetAll()
    expect(sets()).toHaveLength(4)
  })
})

import { describe, expect, it } from "vitest"

import { globalKeyOf, KeyRegistry, SHORTCUTS, type KeyLike } from "./keys.ts"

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

describe("globalKeyOf", () => {
  it("maps the global bindings with Cmd or Ctrl", () => {
    expect(globalKeyOf(key("z", { metaKey: true }))).toBe("undo")
    expect(globalKeyOf(key("Z", { metaKey: true, shiftKey: true }))).toBe(
      "redo"
    )
    expect(globalKeyOf(key("y", { ctrlKey: true }))).toBe("redo")
    expect(globalKeyOf(key("s", { ctrlKey: true }))).toBe("save")
    expect(globalKeyOf(key("n", { metaKey: true }))).toBe("new")
    expect(globalKeyOf(key("g", { metaKey: true }))).toBe("goto")
    expect(globalKeyOf(key(",", { metaKey: true }))).toBe("settings")
    expect(globalKeyOf(key("?", { shiftKey: true }))).toBe("shortcuts")
    expect(globalKeyOf(key("Escape"))).toBe("escape")
  })

  it("leaves pane keys alone", () => {
    for (const value of ["p", "s", "z", "g", ",", "/", "ArrowLeft", "End"]) {
      expect(globalKeyOf(key(value)), value).toBeNull()
    }
    expect(globalKeyOf(key("a", { metaKey: true }))).toBeNull()
    expect(globalKeyOf(key("s", { metaKey: true, altKey: true }))).toBeNull()
  })
})

describe("KeyRegistry", () => {
  it("dispatches to the latest handler of the pane only", () => {
    const keys = new KeyRegistry()
    const seen: string[] = []
    const stopWave = keys.register("wave", () => {
      seen.push("wave")
      return true
    })
    const stopLater = keys.register("wave", () => {
      seen.push("later")
      return false
    })
    const event = {} as KeyboardEvent
    expect(keys.dispatch("wave", event)).toBe(false)
    expect(keys.dispatch("top", event)).toBe(false)
    stopLater()
    expect(keys.dispatch("wave", event)).toBe(true)
    stopWave()
    expect(keys.dispatch("wave", event)).toBe(false)
    expect(seen).toEqual(["later", "wave"])
  })

  it("focuses the registered time field", () => {
    const keys = new KeyRegistry()
    let focused = 0
    keys.focusTimeField()
    keys.setTimeField(() => {
      focused += 1
    })
    keys.focusTimeField()
    expect(focused).toBe(1)
  })
})

it("the shortcut sheet lists every pane group", () => {
  const groups = new Set(SHORTCUTS.map((item) => item.group))
  expect([...groups]).toEqual(["global", "wave", "helicorder"])
  expect(SHORTCUTS.every((item) => item.label.startsWith("keys."))).toBe(true)
})

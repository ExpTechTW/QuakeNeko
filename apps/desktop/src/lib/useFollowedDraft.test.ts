import { describe, expect, it } from "vitest"

import {
  cancelDraft,
  commitDraft,
  type DraftState,
  editDraft,
  initialDraft,
  seeDraft,
} from "./useFollowedDraft.ts"

/** What the hook returns after a render that saw `value`. */
function render<T>(state: DraftState<T>, value: T | undefined) {
  const next = seeDraft(state, value)
  return { state: next, draft: next.draft, dirty: next.edit !== null }
}

describe("following", () => {
  it("starts at the outside value, or the initial draft without one", () => {
    expect(initialDraft("12").draft).toBe("12")
    expect(initialDraft<string>(undefined, () => "init").draft).toBe("init")
    expect(initialDraft("12", () => "init").draft).toBe("12")
    expect(() => initialDraft<string>(undefined)).toThrow()
  })

  it("takes every new outside value while nobody edits", () => {
    let state = initialDraft(1)
    for (const value of [2, 3, 3, 7]) {
      const out = render(state, value)
      state = out.state
      expect(out.draft).toBe(value)
      expect(out.dirty).toBe(false)
    }
  })

  it("returns the same state when the outside value did not change", () => {
    const state = initialDraft("a")
    expect(seeDraft(state, "a")).toBe(state)
    const obj = { x: 1 }
    const objState = initialDraft(obj)
    expect(seeDraft(objState, obj)).toBe(objState)
    expect(seeDraft(objState, { x: 1 })).not.toBe(objState)
    expect(seeDraft(initialDraft(Number.NaN), Number.NaN).seen).toBeNaN()
  })

  it("keeps what it shows while there is nothing to follow", () => {
    let state = initialDraft<number>(undefined, () => 600)
    state = render(state, undefined).state
    expect(state.draft).toBe(600)
    state = render(state, 1800).state
    expect(state.draft).toBe(1800)
    state = render(state, undefined).state
    expect(state.draft).toBe(1800)
    state = render(state, 300).state
    expect(state.draft).toBe(300)
  })
})

describe("editing", () => {
  it("an outside change does not overwrite the draft while it is edited", () => {
    let state = initialDraft("-60")
    state = editDraft(state, "-5")
    state = editDraft(state, "-5.")
    expect(render(state, "-60").draft).toBe("-5.")
    // The live value moved (e.g. rounded, or the auto range ticked).
    const out = render(state, "-6")
    expect(out.draft).toBe("-5.")
    expect(out.dirty).toBe(true)
    state = editDraft(out.state, "-5.5")
    expect(render(state, "-7").draft).toBe("-5.5")
  })

  it("the same text again changes nothing", () => {
    const state = editDraft(initialDraft("a"), "b")
    expect(editDraft(state, "b")).toBe(state)
  })

  it("an edit to the value it already shows still guards it", () => {
    const state = editDraft(initialDraft("12"), "12")
    const out = render(state, "13")
    expect(out.dirty).toBe(true)
    expect(out.draft).toBe("12")
  })
})

describe("commit", () => {
  it("keeps the typed draft until the outside value changes, then follows", () => {
    let state = editDraft(initialDraft(1000), 2000)
    state = commitDraft(state)
    expect(state.edit).toBeNull()
    // The round trip has not come back yet: no flash of the old value.
    let out = render(state, 1000)
    expect(out.draft).toBe(2000)
    expect(out.dirty).toBe(false)
    // It came back, maybe changed (clamped, normalised).
    out = render(out.state, 1990)
    expect(out.draft).toBe(1990)
    out = render(out.state, 2500)
    expect(out.draft).toBe(2500)
  })

  it("follows at once when the outside value moved during the edit", () => {
    let state = initialDraft("2")
    state = editDraft(state, "1")
    state = render(state, "1").state
    state = editDraft(state, "1.2")
    state = render(state, "1.25").state
    expect(state.draft).toBe("1.2")
    state = commitDraft(state)
    expect(state.draft).toBe("1.25")
    expect(render(state, "1.25").draft).toBe("1.25")
  })

  it("a value that moved to nothing keeps the typed draft", () => {
    let state = editDraft(initialDraft(5), 9)
    state = render(state, undefined).state
    state = commitDraft(state)
    expect(render(state, undefined).draft).toBe(9)
    expect(render(state, 4).draft).toBe(4)
  })

  it("does nothing without an edit", () => {
    const state = initialDraft("x")
    expect(commitDraft(state)).toBe(state)
  })
})

describe("cancel", () => {
  it("shows the outside value now", () => {
    let state = editDraft(initialDraft("-60"), "-5.5")
    state = render(state, "-6").state
    state = cancelDraft(state)
    expect(state.draft).toBe("-6")
    expect(state.edit).toBeNull()
    expect(render(state, "-8").draft).toBe("-8")
  })

  it("drops a committed draft that is still waiting", () => {
    let state = commitDraft(editDraft(initialDraft("2"), "2.0"))
    expect(render(state, "2").draft).toBe("2.0")
    state = cancelDraft(state)
    expect(state.draft).toBe("2")
  })

  it("goes back to the draft from before the edit when there is nothing to follow", () => {
    let state = initialDraft<number>(undefined, () => 600)
    state = editDraft(state, 1800)
    expect(cancelDraft(state).draft).toBe(600)
  })

  it("returns the same state when it already follows", () => {
    const state = initialDraft("x")
    expect(cancelDraft(state)).toBe(state)
  })
})

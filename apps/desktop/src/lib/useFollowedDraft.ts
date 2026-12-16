import { useCallback, useState } from "react"

/**
 * A draft that follows an outside value until the user edits it: the text of
 * an input whose value lives elsewhere (a setting, the engine's window, a
 * parent's state).
 *
 * - Following, the draft is the outside value.
 * - `edit` starts an edit: the draft is what the user typed, and an outside
 *   change does not overwrite it.
 * - `commit` ends the edit and hands the draft over. If the outside value
 *   moved during the edit, the draft follows it now; otherwise it keeps what
 *   was typed until the outside value next changes (usually to the committed
 *   value, maybe after a round trip) and follows from then on.
 * - `cancel` ends the edit and shows the outside value now.
 *
 * An outside value of `undefined` means there is nothing to follow: the draft
 * keeps what it shows. Values are compared with `Object.is`, so an object must
 * keep its identity while it means the same thing (memoise it).
 */
export interface FollowedDraft<T> {
  /** What the input shows. */
  draft: T
  /** True from `edit` until `commit` or `cancel`. */
  dirty: boolean
  /** The user changed the input: show `next`, stop following. */
  edit: (next: T) => void
  /** End the edit; the draft follows again (see above). */
  commit: () => void
  /** End the edit and show the outside value now. */
  cancel: () => void
}

/** The hook's state, kept between renders. */
export interface DraftState<T> {
  /** The outside value the last render saw; `undefined` when there was none. */
  seen: T | undefined
  /** What the input shows. */
  draft: T
  /**
   * While the user edits: the outside value (`base`) and the draft (`before`)
   * when the edit began. `null` while the draft follows.
   */
  edit: { base: T | undefined; before: T } | null
}

/** The first state: the outside value, or `initial()` when there is none. */
export function initialDraft<T>(
  value: T | undefined,
  initial?: () => T
): DraftState<T> {
  if (value !== undefined) {
    return { seen: value, draft: value, edit: null }
  }
  if (!initial) {
    throw new Error("useFollowedDraft: no value and no initial draft")
  }
  return { seen: undefined, draft: initial(), edit: null }
}

/**
 * A render saw `value`. Following, a new outside value replaces the draft;
 * editing, it is only noted. Returns `state` itself when nothing changed.
 */
export function seeDraft<T>(
  state: DraftState<T>,
  value: T | undefined
): DraftState<T> {
  if (Object.is(state.seen, value)) {
    return state
  }
  if (state.edit) {
    return { ...state, seen: value }
  }
  return {
    seen: value,
    draft: value === undefined ? state.draft : value,
    edit: null,
  }
}

/** The user changed the input to `next`. */
export function editDraft<T>(state: DraftState<T>, next: T): DraftState<T> {
  if (state.edit && Object.is(state.draft, next)) {
    return state
  }
  return {
    seen: state.seen,
    draft: next,
    edit: state.edit ?? { base: state.seen, before: state.draft },
  }
}

/**
 * Ends the edit. An outside value that moved meanwhile shows now; otherwise
 * the typed draft stays until the outside value next changes.
 */
export function commitDraft<T>(state: DraftState<T>): DraftState<T> {
  if (!state.edit) {
    return state
  }
  const moved = !Object.is(state.seen, state.edit.base)
  if (moved && state.seen !== undefined) {
    return { seen: state.seen, draft: state.seen, edit: null }
  }
  return { seen: state.seen, draft: state.draft, edit: null }
}

/**
 * Ends the edit and shows the outside value; with none, the draft from
 * before the edit.
 */
export function cancelDraft<T>(state: DraftState<T>): DraftState<T> {
  const draft =
    state.seen !== undefined ? state.seen : (state.edit?.before ?? state.draft)
  if (!state.edit && Object.is(state.draft, draft)) {
    return state
  }
  return { seen: state.seen, draft, edit: null }
}

/**
 * A draft of `value` that the user can edit without the outside value
 * overwriting it; see `FollowedDraft`. The draft is derived during render
 * (no effect), so a new outside value shows in the same render.
 */
export function useFollowedDraft<T>(value: T): FollowedDraft<T>
export function useFollowedDraft<T>(
  value: T | undefined,
  initial: () => T
): FollowedDraft<T>
export function useFollowedDraft<T>(
  value: T | undefined,
  initial?: () => T
): FollowedDraft<T> {
  const [state, setState] = useState(() => initialDraft(value, initial))
  // React's "store information from previous renders": a new outside value
  // updates the state while rendering, and React renders again at once.
  const current = seeDraft(state, value)
  if (current !== state) {
    setState(current)
  }
  const edit = useCallback(
    (next: T) => setState((prev) => editDraft(prev, next)),
    []
  )
  const commit = useCallback(() => setState(commitDraft), [])
  const cancel = useCallback(() => setState(cancelDraft), [])
  return {
    draft: current.draft,
    dirty: current.edit !== null,
    edit,
    commit,
    cancel,
  }
}

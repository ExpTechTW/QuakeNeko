/**
 * The keyboard focus ring (docs/UI_REDESIGN.md section 4): a 2 px solid
 * outline, 1 px outside the element, in `--ring`, while focus came from the
 * keyboard (`:focus-visible`). `src/index.css` puts the same ring on every
 * element in its base layer; a control that sets `outline-none` (a utility,
 * which beats the base layer) adds `FOCUS_RING` to get it back.
 */
export const FOCUS_RING =
  "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-solid focus-visible:outline-ring"

/**
 * The same ring on a field's frame while the input inside it has keyboard
 * focus (`TimeField`: the input and its zone label share one border).
 */
export const FOCUS_RING_WITHIN =
  "has-focus-visible:outline-2 has-focus-visible:outline-offset-1 has-focus-visible:outline-solid has-focus-visible:outline-ring"

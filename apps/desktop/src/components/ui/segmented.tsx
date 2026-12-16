import { Toggle as TogglePrimitive } from "@base-ui/react/toggle"
import { ToggleGroup as ToggleGroupPrimitive } from "@base-ui/react/toggle-group"
import { cn } from "cn"

import { buttonVariants } from "./button.tsx"
import { FOCUS_RING } from "./focus-ring.ts"

/**
 * A single-choice segmented control: toggle buttons in a `group`, at most one
 * pressed (`aria-pressed`). Arrow keys move focus between the buttons, Space
 * or Enter presses the focused one, and Tab enters and leaves the group as one
 * stop. `value` is the pressed item (null: none, as for a mixed selection).
 * Each item's `onClick` does its action, so pressing the pressed item again
 * does what it always did. `className` is the group's layout and frame.
 */
function Segmented<Value extends string>({
  value,
  ...props
}: Omit<
  ToggleGroupPrimitive.Props<Value>,
  "value" | "defaultValue" | "onValueChange" | "multiple"
> & {
  value: Value | null
}) {
  return (
    <ToggleGroupPrimitive<Value>
      data-slot="segmented"
      value={value === null ? [] : [value]}
      {...props}
    />
  )
}

/**
 * One button of a `Segmented`. It looks like an xs `Button`: secondary while
 * pressed (with the pressed underline from `src/index.css`), ghost otherwise;
 * `variant="ghost"` keeps it ghost. `plain` drops the button look but keeps
 * the focus ring, for strips styled by hand; `className` may then depend on
 * whether it is pressed.
 */
function SegmentedItem<Value extends string>({
  variant,
  plain = false,
  className,
  ...props
}: Omit<
  TogglePrimitive.Props<Value>,
  "className" | "value" | "pressed" | "defaultPressed" | "onPressedChange"
> & {
  value: Value
  variant?: "ghost"
  plain?: boolean
  className?: string | ((pressed: boolean) => string)
}) {
  return (
    <TogglePrimitive<Value>
      data-slot={plain ? undefined : "button"}
      className={(state) => {
        const extra =
          typeof className === "function" ? className(state.pressed) : className
        if (plain) {
          return cn(FOCUS_RING, extra)
        }
        const look = variant ?? (state.pressed ? "secondary" : "ghost")
        return cn(buttonVariants({ variant: look, size: "xs" }), extra)
      }}
      {...props}
    />
  )
}

export { Segmented, SegmentedItem }

/** Shared classes for base-ui menus and context menus (DESIGN.md: dense, quiet). */
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"

/**
 * base-ui positions menus with the Positioner, so the stacking order must sit
 * there: on the Popup it would lose to the splitter and sticky table heads.
 */
export const MENU_POSITIONER = "z-50 outline-none"

export const MENU_POPUP =
  "min-w-36 rounded-[3px] border bg-popover p-1 text-ui text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"

/** An item: highlighted under the pointer, and the focus ring on keyboard focus. */
export const MENU_ITEM = `flex h-(--list-row) cursor-default items-center gap-2 rounded-[3px] px-2 whitespace-nowrap outline-none select-none data-disabled:opacity-50 data-highlighted:bg-muted ${FOCUS_RING}`

export const MENU_LABEL = "px-2 py-1 text-ui-sm text-muted-foreground"

export const MENU_SEPARATOR = "my-1 h-px bg-border"

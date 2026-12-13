export { MENU_POSITIONER as POSITIONER } from "@/shell/menu.ts"

/**
 * Menu classes for the wave pane. Same shape as `src/shell/menu.ts`, but the
 * highlighted item uses `--panel` so it shows on the `--raised` popup. The
 * stacking order sits on the Positioner (`POSITIONER`), never the Popup.
 */
export const POPUP =
  "min-w-36 rounded-[3px] border bg-popover p-1 text-[12px] text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"

export const ITEM =
  "flex h-6 w-full cursor-default items-center gap-2 rounded-[3px] px-2 text-left whitespace-nowrap outline-none select-none hover:bg-panel data-disabled:opacity-50 data-highlighted:bg-panel disabled:opacity-50 disabled:hover:bg-transparent"

export const LABEL = "px-2 py-1 text-[11px] text-muted-foreground"

export const SEPARATOR = "my-1 h-px bg-border"

/** The check column of radio-like items. */
export const CHECK = "w-3 shrink-0 text-center text-accent"

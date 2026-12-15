/**
 * Menu classes for the wave pane. The popup, label and separator are the
 * shared ones from `src/shell/menu.ts`; only the item differs: its highlight
 * uses `--panel` so it shows on the `--raised` popup. The stacking order sits
 * on the Positioner (`POSITIONER`), never the Popup.
 */
export {
  MENU_LABEL as LABEL,
  MENU_POPUP as POPUP,
  MENU_POSITIONER as POSITIONER,
  MENU_SEPARATOR as SEPARATOR,
} from "@/shell/menu.ts"

export const ITEM =
  "flex h-6 w-full cursor-default items-center gap-2 rounded-[3px] px-2 text-left whitespace-nowrap outline-none select-none hover:bg-panel data-disabled:opacity-50 data-highlighted:bg-panel disabled:opacity-50 disabled:hover:bg-transparent"

/** The check column of radio-like items. */
export const CHECK = "w-3 shrink-0 text-center text-accent"

import { Tooltip } from "@base-ui/react/tooltip"
import { TriangleAlertIcon } from "lucide-react"

import { StatusIcon } from "@/components/StatusIcon.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import type { MessageView } from "@/engine/client.ts"
import { STATUS_LEVEL_STYLE } from "@/lib/status.ts"
import { MENU_POSITIONER } from "@/shell/menu.ts"
import { cn } from "cn"
import {
  magnitudeWarningLabel,
  magnitudeWarningLines,
  type Translate,
} from "./panel.ts"

/** The mark: a ⚠ in the warning token, as tall as the text beside it. */
const MARK = cn(
  "inline-flex shrink-0 items-center justify-center rounded-[2px]",
  STATUS_LEVEL_STYLE.warn.text
)

/**
 * The ⚠ beside a magnitude the engine says may be inaccurate
 * (`warnings`); nothing without a reason. Its accessible name says
 * `可能不準確：` and every reason, so the colour is never the only signal.
 * Hover or keyboard focus shows the reasons, one line each, with their
 * numbers. Inside a button (`inButton`), where no other control may sit,
 * it is a labelled image whose reasons are its native tooltip.
 */
export function MagnitudeWarning({
  warnings,
  t,
  inButton = false,
  className,
}: {
  warnings: readonly MessageView[] | null | undefined
  t: Translate
  inButton?: boolean
  className?: string
}) {
  const lines = magnitudeWarningLines(warnings, t)
  const label = magnitudeWarningLabel(lines, t)
  if (label === null) {
    return null
  }
  const icon = <TriangleAlertIcon aria-hidden="true" className="size-3" />
  if (inButton) {
    return (
      <span
        role="img"
        data-magnitude-warning
        aria-label={label}
        title={[t("event.mag_warning_title"), ...lines].join("\n")}
        className={cn(MARK, className)}
      >
        {icon}
      </span>
    )
  }
  return (
    <Tooltip.Root>
      {/* `title=""`: the cell's or the row's own tooltip stays off the mark. */}
      <Tooltip.Trigger
        tabIndex={0}
        data-ui="control"
        data-magnitude-warning
        aria-label={label}
        title=""
        className={cn(MARK, "cursor-help outline-none", FOCUS_RING, className)}
      >
        {icon}
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Positioner className={MENU_POSITIONER} sideOffset={4}>
          <Tooltip.Popup
            data-magnitude-warning-tip
            className="flex max-w-80 flex-col gap-0.5 rounded-[3px] border bg-popover px-2 py-1.5 text-left font-sans text-ui-sm font-normal break-words whitespace-normal text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none"
          >
            <MagnitudeWarningReasons lines={lines} t={t} />
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  )
}

/** The tooltip's text: what the mark means, then one line per reason. */
export function MagnitudeWarningReasons({
  lines,
  t,
}: {
  lines: readonly string[]
  t: Translate
}) {
  return (
    <>
      <span className="flex items-center gap-1 font-medium">
        <StatusIcon level="warn" />
        {t("event.mag_warning_title")}
      </span>
      {lines.map((line) => (
        <span key={line} data-magnitude-warning-reason className="block">
          {line}
        </span>
      ))}
    </>
  )
}

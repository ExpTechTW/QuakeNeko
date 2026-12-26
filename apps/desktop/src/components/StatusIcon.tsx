import {
  CheckIcon,
  MinusIcon,
  TriangleAlertIcon,
  XIcon,
  type LucideIcon,
} from "lucide-react"

import { STATUS_LEVEL_STYLE, type StatusLevel } from "@/lib/status.ts"
import { cn } from "cn"

/** Each status level's shape: ✓ ok, ⚠ warn, ✕ danger, – neutral. */
const ICON: Record<StatusLevel, LucideIcon> = {
  ok: CheckIcon,
  warn: TriangleAlertIcon,
  danger: XIcon,
  none: MinusIcon,
}

/**
 * A status level's icon in its token, so a status is never told by colour
 * alone (docs/DESIGN.md, "Status and channel health"). Decorative: the words
 * beside it or the parent's label say the same.
 */
export function StatusIcon({
  level,
  className,
}: {
  level: StatusLevel
  className?: string
}) {
  const Icon = ICON[level]
  return (
    <Icon
      aria-hidden="true"
      data-status-icon={level}
      className={cn(
        "size-3 shrink-0",
        STATUS_LEVEL_STYLE[level].text,
        className
      )}
    />
  )
}

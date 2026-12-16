import type { HTMLAttributes } from "react"
import { cn } from "cn"

/** A section heading or field label: `text-ui-sm`, medium, muted. */
export function SectionLabel({
  as: Tag = "p",
  className,
  ...props
}: HTMLAttributes<HTMLElement> & { as?: "p" | "span" | "h3" | "h4" }) {
  return (
    <Tag
      className={cn("text-ui-sm font-medium text-muted-foreground", className)}
      {...props}
    />
  )
}

import type { HTMLAttributes } from "react"
import { cn } from "cn"

/** A section heading or field label: 11 px, medium, muted. */
export function SectionLabel({
  as: Tag = "p",
  className,
  ...props
}: HTMLAttributes<HTMLElement> & { as?: "p" | "span" | "h3" | "h4" }) {
  return (
    <Tag
      className={cn("text-[11px] font-medium text-muted-foreground", className)}
      {...props}
    />
  )
}

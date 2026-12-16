import type { ComponentProps } from "react"
import { cn } from "cn"

/** A key cap, as the shortcut sheet draws it: 4 px shorter than a control. */
export function Kbd({ className, ...props }: ComponentProps<"kbd">) {
  return (
    <kbd
      className={cn(
        "inline-flex h-[calc(var(--control-h)-4px)] min-w-[calc(var(--control-h)-4px)] items-center justify-center rounded-[3px] border bg-background px-1 font-mono text-ui-sm leading-none",
        className
      )}
      {...props}
    />
  )
}

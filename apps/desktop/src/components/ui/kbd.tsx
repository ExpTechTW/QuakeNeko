import type { ComponentProps } from "react"
import { cn } from "cn"

/** A key cap, as the shortcut sheet draws it. */
export function Kbd({ className, ...props }: ComponentProps<"kbd">) {
  return (
    <kbd
      className={cn(
        "inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[3px] border bg-background px-1 font-mono text-[11px] leading-none",
        className
      )}
      {...props}
    />
  )
}

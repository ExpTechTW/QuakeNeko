import type { ComponentProps } from "react"

import { cn } from "cn"

/** A small on/off switch: its name, then the track with its knob. */
export function Switch({
  checked,
  children,
  ...button
}: { checked: boolean } & ComponentProps<"button">) {
  return (
    <button
      type="button"
      tabIndex={0}
      role="switch"
      aria-checked={checked}
      data-ui="control"
      className="flex shrink-0 cursor-pointer items-center gap-1.5 rounded-[3px] px-1.5 py-0.5 text-micro text-muted-foreground transition-colors hover:bg-panel/80 hover:text-foreground"
      {...button}
    >
      <span>{children}</span>
      <span
        aria-hidden="true"
        className={cn(
          "relative inline-flex h-3.5 w-6 shrink-0 items-center rounded-full border transition-colors",
          checked ? "border-accent/60 bg-accent/80" : "border-border bg-panel"
        )}
      >
        <span
          className={cn(
            "block size-2.5 rounded-full bg-background transition-transform",
            checked ? "translate-x-2.5" : "translate-x-0.5"
          )}
        />
      </span>
    </button>
  )
}

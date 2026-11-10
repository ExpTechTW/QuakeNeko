import { cn } from "cn"

/** 12 px CSS spinner. Motion is dropped with the rest of the UI. */
export function Spinner({ className }: { className?: string }) {
  return (
    <span
      data-spinner
      aria-hidden
      className={cn(
        "inline-block size-3 shrink-0 animate-spin rounded-full border border-current border-t-transparent",
        className
      )}
    />
  )
}

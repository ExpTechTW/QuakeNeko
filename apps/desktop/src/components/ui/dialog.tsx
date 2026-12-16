import type { ReactNode } from "react"
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog"
import { cn } from "cn"

import { FOCUS_RING } from "./focus-ring.ts"

/**
 * Widths, from the modals that use them: a confirm (sm), channel details
 * (md), the event share report (lg), the analysis share preview (full) and
 * Settings (xl: also a height, about 960 × 720, at most 94vw × 90vh).
 */
const SIZES = {
  sm: "w-96",
  md: "w-[660px]",
  lg: "w-[min(92vw,880px)]",
  full: "w-[min(94vw,1040px)]",
  xl: "h-[min(90vh,720px)] w-[min(94vw,960px)]",
} as const

type DialogSize = keyof typeof SIZES

/**
 * A modal dialog: portal, backdrop, focus trap, `Esc` (innermost first, and
 * the key goes no further) and focus back on the element that had it when the
 * dialog opened. Put a `DialogTitle` inside: the popup is labelled by it.
 * `className` sets the layout (padding, flex, height); the frame stays.
 * Other props (`data-*`, `initialFocus`, `finalFocus`) go on the popup.
 */
function Dialog({
  open = true,
  onOpenChange,
  size = "sm",
  className,
  children,
  ...props
}: Omit<DialogPrimitive.Popup.Props, "className" | "children"> & {
  open?: boolean
  onOpenChange: (open: boolean) => void
  size?: DialogSize
  className?: string
  children: ReactNode
}) {
  return (
    <DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Backdrop className="fixed inset-0 z-40 bg-black/40" />
        <DialogPrimitive.Popup
          data-slot="dialog"
          className={cn(
            "fixed top-1/2 left-1/2 z-50 max-h-[calc(100vh-2rem)] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-[3px] border bg-panel p-3 text-[12px] text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none",
            SIZES[size],
            className
          )}
          {...props}
        >
          {children}
        </DialogPrimitive.Popup>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  )
}

/** The dialog's title; its id labels the popup (`aria-labelledby`). */
function DialogTitle({
  className,
  ...props
}: Omit<DialogPrimitive.Title.Props, "className"> & { className?: string }) {
  return (
    <DialogPrimitive.Title
      className={cn("text-[12px] font-medium", className)}
      {...props}
    />
  )
}

/** Closes the dialog it is in; `className` is its look, the focus ring added. */
function DialogClose({
  className,
  ...props
}: Omit<DialogPrimitive.Close.Props, "className"> & { className?: string }) {
  return (
    <DialogPrimitive.Close className={cn(className, FOCUS_RING)} {...props} />
  )
}

export { Dialog, DialogClose, DialogTitle, type DialogSize }

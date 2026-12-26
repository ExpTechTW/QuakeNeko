import type { ReactNode, RefObject } from "react"

import { buttonVariants } from "@/components/ui/button.tsx"
import {
  Dialog,
  DialogClose,
  DialogTitle,
  type DialogSize,
} from "@/components/ui/dialog.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { useActions, useLocale } from "@/state/provider.tsx"

/**
 * The open `workspace.modal`: a titled dialog that closes the modal.
 * `className` lays out the popup (Settings: a column whose body fills it).
 * `initialFocus` is the element focused when it opens (the first control
 * otherwise: the close button). `onClose` runs in place of closing the modal.
 */
export function ModalShell({
  kind,
  title,
  size = "sm",
  className,
  initialFocus,
  onClose,
  children,
}: {
  kind: string
  title: string
  size?: DialogSize
  className?: string
  initialFocus?: RefObject<HTMLElement | null>
  onClose?: () => void
  children: ReactNode
}) {
  const { t } = useLocale()
  const actions = useActions()
  const close = onClose ?? actions.closeModal
  return (
    <Dialog
      onOpenChange={(open) => {
        if (!open) {
          close()
        }
      }}
      size={size}
      className={className}
      initialFocus={initialFocus}
      data-overlay="modal"
      data-modal={kind}
    >
      <div className="mb-3 flex shrink-0 items-center justify-between gap-2">
        <DialogTitle>{title}</DialogTitle>
        <DialogClose
          data-ui="control"
          aria-label={t("action.close")}
          className={buttonVariants({ variant: "ghost", size: "xs" })}
        >
          {t("action.close")}
        </DialogClose>
      </div>
      {children}
    </Dialog>
  )
}

/** A settings field label, spaced from the field above. */
export function Label({ children }: { children: ReactNode }) {
  return (
    <SectionLabel data-ui="label" className="mt-3 first:mt-0">
      {children}
    </SectionLabel>
  )
}

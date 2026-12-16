import type { ReactNode } from "react"
import { Dialog } from "@base-ui/react/dialog"

import { buttonVariants } from "@/components/ui/button.tsx"
import { useActions, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

export function ModalShell({
  kind,
  title,
  width = "w-96",
  children,
}: {
  kind: string
  title: string
  width?: string
  children: ReactNode
}) {
  const { t } = useLocale()
  const actions = useActions()
  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) {
          actions.closeModal()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Popup
          data-overlay="modal"
          data-modal={kind}
          className={cn(
            "fixed top-1/2 left-1/2 z-50 max-h-[calc(100vh-2rem)] max-w-[calc(100vw-2rem)] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-[3px] border bg-panel p-3 text-[12px] text-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)] outline-none",
            width
          )}
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <Dialog.Title className="text-[12px] font-medium">
              {title}
            </Dialog.Title>
            <Dialog.Close
              data-ui="control"
              aria-label={t("action.close")}
              className={buttonVariants({ variant: "ghost", size: "xs" })}
            >
              {t("action.close")}
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}

export function Label({ children }: { children: ReactNode }) {
  return (
    <p
      data-ui="label"
      className="mt-3 text-[11px] font-medium text-muted-foreground first:mt-0"
    >
      {children}
    </p>
  )
}

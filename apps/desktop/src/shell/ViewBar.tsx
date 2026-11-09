import { Tooltip } from "@base-ui/react/tooltip"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { translate, type Locale } from "@/i18n/index.ts"
import { cn } from "cn"

export type StageView = "waves" | "map"

export function ViewBar({
  locale,
  view,
  onView,
}: {
  locale: Locale
  view: StageView
  onView: (view: StageView) => void
}) {
  const t = (key: string) => translate(locale, key)
  return (
    <div className="flex h-8 shrink-0 items-center gap-1 border-b px-2">
      <Button
        data-ui="control"
        size="xs"
        variant={view === "waves" ? "secondary" : "ghost"}
        aria-pressed={view === "waves"}
        onClick={() => onView("waves")}
      >
        {t("panel.waves")}
      </Button>
      <DisabledView
        label={t("panel.helicorder")}
        tip={t("tip.canvas_helicorder")}
      />
      <Button
        data-ui="control"
        size="xs"
        variant={view === "map" ? "secondary" : "ghost"}
        aria-pressed={view === "map"}
        onClick={() => onView("map")}
      >
        {t("panel.map")}
      </Button>
    </div>
  )
}

function DisabledView({ label, tip }: { label: string; tip: string }) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        data-ui="control"
        aria-disabled="true"
        className={cn(
          buttonVariants({ variant: "ghost", size: "xs" }),
          "opacity-50"
        )}
        onClick={(event) => event.preventDefault()}
      >
        {label}
      </Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Positioner side="bottom">
          <Tooltip.Popup className="z-50 rounded-md border bg-popover px-2 py-1 text-xs text-popover-foreground shadow-md">
            {tip}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  )
}

import { useState } from "react"
import { Menu } from "@base-ui/react/menu"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import type { EventCommand, EventView, MessageView } from "@/engine/client.ts"
import { fill, translate, type Locale } from "@/i18n/index.ts"

const MODELS: { value: string; label: string }[] = [
  { value: "taiwan_h14_1d", label: "Taiwan H14 1-D" },
  { value: "taiwan_1d", label: "Taiwan 1-D" },
  { value: "swarm_default", label: "Swarm default" },
  { value: "tw_ps_h14", label: "TW-PS-H14 3-D" },
]

export function Inspector({
  event,
  locale,
  onEvent,
}: {
  event: EventView
  locale: Locale
  onEvent: (cmd: EventCommand) => void
}) {
  const t = (key: string) => translate(locale, key)
  const [model, setModel] = useState("taiwan_h14_1d")
  const modelLabel = MODELS.find((item) => item.value === model)?.label ?? model
  const pending = event.pending !== null

  return (
    <aside
      data-inspector
      className="flex w-80 shrink-0 flex-col gap-3 overflow-y-auto border-l p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-medium">{t("inspector.title")}</h2>
        <Button
          size="xs"
          variant="outline"
          onClick={() => onEvent({ type: "close_event" })}
        >
          {t("inspector.close")}
        </Button>
      </div>
      {event.message ? (
        <p data-event-message className="text-sm">
          {fill(t(event.message.key), event.message.args)}
        </p>
      ) : null}
      <h3 className="text-sm font-medium">1. {t("inspector.step_pick")}</h3>
      <div className="flex flex-col items-start gap-2">
        <h3 className="text-sm font-medium">2. {t("inspector.step_auto")}</h3>
        <BlockedButton
          label={t("inspector.run_auto")}
          reason={reasonText(t, event.prerequisites.autopick)}
          disabled={pending || event.prerequisites.autopick !== null}
          onClick={() => onEvent({ type: "auto_pick", method: "phasenet" })}
        />
      </div>
      <div className="flex flex-col items-start gap-2">
        <h3 className="text-sm font-medium">3. {t("inspector.step_locate")}</h3>
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs text-muted-foreground">{t("inspector.model")}</span>
          <Menu.Root>
            <Menu.Trigger
              className={buttonVariants({ variant: "outline", size: "xs" })}
            >
              {modelLabel}
            </Menu.Trigger>
            <Menu.Portal>
              <Menu.Positioner>
                <Menu.Popup className="z-50 min-w-36 rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                  {MODELS.map((item) => (
                    <Menu.Item
                      key={item.value}
                      className="cursor-default rounded-md px-2 py-1.5 text-sm outline-none data-highlighted:bg-muted"
                      onClick={() => setModel(item.value)}
                    >
                      {item.label}
                    </Menu.Item>
                  ))}
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        </div>
        <BlockedButton
          label={t("inspector.run_locate")}
          reason={reasonText(t, event.prerequisites.locate)}
          disabled={pending || event.prerequisites.locate !== null}
          onClick={() =>
            onEvent({ type: "locate", model, station_terms: false })
          }
        />
      </div>
      <div className="flex flex-col items-start gap-2">
        <h3 className="text-sm font-medium">4. {t("inspector.step_magnitude")}</h3>
        <BlockedButton
          label={t("inspector.run_magnitude")}
          reason={reasonText(t, event.prerequisites.magnitudes)}
          disabled={pending || event.prerequisites.magnitudes !== null}
          onClick={() => onEvent({ type: "compute_magnitudes" })}
        />
      </div>
    </aside>
  )
}

function reasonText(
  t: (key: string) => string,
  message: MessageView | null
): string | null {
  if (!message) {
    return null
  }
  return fill(t(message.key), message.args)
}

function BlockedButton({
  label,
  reason,
  disabled,
  onClick,
}: {
  label: string
  reason: string | null
  disabled: boolean
  onClick: () => void
}) {
  const button = (
    <Button size="xs" variant="outline" disabled={disabled} onClick={onClick}>
      {label}
    </Button>
  )
  if (!reason) {
    return button
  }
  return (
    <span title={reason} className="inline-flex w-fit max-w-full">
      {button}
    </span>
  )
}

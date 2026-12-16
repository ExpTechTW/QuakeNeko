import { ContextMenu } from "@base-ui/react/context-menu"
import { ChevronRightIcon } from "lucide-react"

import { fill, translate, type Locale } from "@/i18n/index.ts"
import type { Phase } from "@/state/workspace.ts"
import { cn } from "cn"
import { usePickCommands } from "./commands.ts"
import { rowLabel } from "./interact.ts"
import { markColor, phaseColor, type WaveMark } from "./marks.ts"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"

/** The pick a wave context menu opened on. */
export type PickMenuTarget = {
  kind: "pick"
  mark: WaveMark
  rowNslc: string
  polarity: "Up" | "Down" | "Unknown"
  label: string
}

const POLARITIES: {
  value: "Up" | "Down" | "Unknown"
  label: string
  glyph: string
}[] = [
  { value: "Up", label: "wave.polarity_up", glyph: "▲" },
  { value: "Down", label: "wave.polarity_down", glyph: "▼" },
  { value: "Unknown", label: "wave.polarity_unknown", glyph: "" },
]

/** The pick context menu: phase, polarity, weight, event and delete. */
export function PickMenu({
  target,
  locked,
  locale,
  onSwitch,
}: {
  target: PickMenuTarget
  locked: boolean
  locale: Locale
  onSwitch: (eventId: string) => void
}) {
  const picks = usePickCommands()
  const t = (key: string) => translate(locale, key)
  const mark = target.mark
  const id = mark.id
  const owner =
    mark.owner === "unassociated"
      ? t("pick.unassociated")
      : mark.owner === "other"
        ? fill(t("pick.event"), { number: String(mark.number ?? "?") })
        : null
  return (
    <>
      <div className={cn(LABEL, "flex items-center gap-2")}>
        <span
          className="font-mono font-semibold"
          style={{ color: markColor(mark) }}
        >
          {target.label}
        </span>
        <span className="font-mono">{rowLabel(mark.nslc)}</span>
        {owner ? (
          <span data-pick-owner className="ml-auto pl-2">
            {owner}
          </span>
        ) : null}
      </div>
      {/* The engine refuses pick edits while a job runs. */}
      {locked ? (
        <div data-busy-reason className={LABEL}>
          {t("events.busy")}
        </div>
      ) : null}
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="phase"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.phase")}
          <span className="flex items-center gap-1">
            <span className="font-mono text-muted-foreground">
              {mark.phase}
            </span>
            <ChevronRightIcon className="size-3 text-muted-foreground" />
          </span>
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={mark.phase}
                onValueChange={(value: Phase) => {
                  if (value !== mark.phase) {
                    picks.phase(id, value)
                  }
                }}
              >
                {(["P", "S"] as const).map((phase) => (
                  <ContextMenu.RadioItem
                    key={phase}
                    value={phase}
                    closeOnClick
                    data-phase={phase}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    <span
                      className="font-mono"
                      style={{ color: phaseColor(phase) }}
                    >
                      {phase}
                    </span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="polarity"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.polarity")}
          <ChevronRightIcon className="size-3 text-muted-foreground" />
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={target.polarity}
                onValueChange={(value: "Up" | "Down" | "Unknown") =>
                  picks.polarity(id, value)
                }
              >
                {POLARITIES.map((item) => (
                  <ContextMenu.RadioItem
                    key={item.value}
                    value={item.value}
                    closeOnClick
                    data-polarity={item.value}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    {t(item.label)}
                    <span className="ml-auto pl-4 text-muted-foreground">
                      {item.glyph}
                    </span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.SubmenuRoot disabled={locked}>
        <ContextMenu.SubmenuTrigger
          data-menu="weight"
          className={cn(ITEM, "justify-between")}
        >
          {t("wave.weight")}
          <span className="flex items-center gap-1">
            <span className="font-mono text-muted-foreground">
              {mark.weight}
            </span>
            <ChevronRightIcon className="size-3 text-muted-foreground" />
          </span>
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner
            className={POSITIONER}
            alignOffset={-4}
            sideOffset={2}
          >
            <ContextMenu.Popup className={POPUP}>
              <ContextMenu.RadioGroup
                value={mark.weight}
                onValueChange={(value: number) => picks.weight(id, value)}
              >
                {[0, 1, 2, 3, 4].map((weight) => (
                  <ContextMenu.RadioItem
                    key={weight}
                    value={weight}
                    closeOnClick
                    data-weight={weight}
                    className={ITEM}
                  >
                    <span className={CHECK}>
                      <ContextMenu.RadioItemIndicator>
                        ✓
                      </ContextMenu.RadioItemIndicator>
                    </span>
                    <span className="font-mono">{weight}</span>
                  </ContextMenu.RadioItem>
                ))}
              </ContextMenu.RadioGroup>
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="associate"
        className={ITEM}
        disabled={locked || mark.owner === "current"}
        onClick={() => picks.associate(id)}
      >
        {t("pick.associate")}
        <span className="ml-auto pl-4 font-mono text-muted-foreground">A</span>
      </ContextMenu.Item>
      <ContextMenu.Item
        data-menu="unassociate"
        className={ITEM}
        disabled={locked || mark.owner === "unassociated"}
        onClick={() => picks.unassociate(id)}
      >
        {t("pick.unassociate")}
        <span className="ml-auto pl-4 font-mono text-muted-foreground">U</span>
      </ContextMenu.Item>
      {mark.owner === "other" && mark.eventId !== null ? (
        <ContextMenu.Item
          data-menu="switch-event"
          className={ITEM}
          disabled={locked}
          onClick={() => {
            if (mark.eventId !== null) {
              onSwitch(mark.eventId)
            }
          }}
        >
          {fill(t("pick.switch_event"), {
            number: String(mark.number ?? "?"),
          })}
        </ContextMenu.Item>
      ) : null}
      <ContextMenu.Separator className={SEPARATOR} />
      <ContextMenu.Item
        data-menu="delete-pick"
        className={cn(ITEM, "text-danger")}
        disabled={locked}
        onClick={() => picks.remove(id)}
      >
        {t("wave.delete_pick")}
      </ContextMenu.Item>
    </>
  )
}

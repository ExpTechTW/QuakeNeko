import type { ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import { CheckIcon, ChevronDownIcon } from "lucide-react"

import type { MessageView, VelocityModelView } from "@/engine/client.ts"
import { MENU_ITEM, MENU_LABEL, MENU_POPUP } from "@/shell/menu.ts"
import { cn } from "cn"
import { isFailure, messageText, type Translate } from "./panel.ts"

interface Choice {
  value: string
  label: string
}

/**
 * A compact single-choice menu with a check on the current value: the
 * `choices`, or the `groups`, each under its label.
 */
export function ChoiceMenu({
  value,
  choices = [],
  groups = [],
  disabled,
  title,
  data,
  onChange,
}: {
  value: string
  choices?: readonly Choice[]
  groups?: readonly { label: string; choices: readonly Choice[] }[]
  disabled: boolean
  title?: string
  data?: string
  onChange: (value: string) => void
}) {
  const every = [...choices, ...groups.flatMap((group) => group.choices)]
  const label = every.find((choice) => choice.value === value)?.label ?? value
  const item = (choice: Choice) => (
    <Menu.Item
      key={choice.value}
      data-choice-item={choice.value}
      className={MENU_ITEM}
      onClick={() => onChange(choice.value)}
    >
      <span className="flex w-3 justify-center">
        {choice.value === value ? <CheckIcon className="size-3" /> : null}
      </span>
      {choice.label}
    </Menu.Item>
  )
  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-choice={data}
        data-value={value}
        disabled={disabled}
        title={title}
        className="inline-flex h-(--control-h) min-w-0 items-center gap-1 rounded-[3px] border px-1.5 hover:bg-raised disabled:pointer-events-none disabled:opacity-50"
      >
        <span className="min-w-0 truncate">{label}</span>
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-50" align="start" sideOffset={2}>
          <Menu.Popup
            className={cn(MENU_POPUP, "max-h-[70vh] overflow-y-auto")}
          >
            {choices.map(item)}
            {groups.map((group) => (
              <Menu.Group key={group.label} data-choice-group={group.label}>
                <Menu.GroupLabel className={MENU_LABEL}>
                  {group.label}
                </Menu.GroupLabel>
                {group.choices.map(item)}
              </Menu.Group>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

/**
 * The engine's message for the last action, under the place it concerns.
 * Failures are `--danger`. The text is selectable so a saved or exported
 * path can be copied.
 */
export function MessageLine({
  message,
  t,
  models,
}: {
  message: MessageView | null
  t: Translate
  /** The engine's catalogue: notes name its models in the page's language. */
  models?: readonly VelocityModelView[]
}) {
  const text = messageText(message, t, models)
  if (!message || text === null) {
    return null
  }
  const failed = isFailure(message.key)
  return (
    <p
      data-ui="label"
      data-event-message={message.key}
      data-failed={failed ? "true" : "false"}
      className={cn(
        "max-w-full cursor-text text-ui-sm [overflow-wrap:anywhere] select-text",
        failed ? "text-danger" : "text-foreground"
      )}
    >
      {text}
    </p>
  )
}

/** Out-of-date notice: an accent bar, the text, and an optional action. */
export function StaleBanner({
  data,
  text,
  children,
}: {
  data: string
  text: string
  children?: ReactNode
}) {
  return (
    <div
      data-stale={data}
      className="flex min-w-0 items-center gap-2 rounded-[3px] border-l-2 border-accent bg-raised py-1 pr-1 pl-2"
    >
      <p data-ui="label" className="min-w-0 flex-1 text-ui-sm break-words">
        {text}
      </p>
      {children}
    </div>
  )
}

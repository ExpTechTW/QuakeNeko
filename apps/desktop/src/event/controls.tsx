import type { ReactNode } from "react"
import { Menu } from "@base-ui/react/menu"
import { CheckIcon, ChevronDownIcon, ChevronRightIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { MessageView } from "@/engine/client.ts"
import { MENU_ITEM, MENU_POPUP } from "@/shell/menu.ts"
import { cn } from "cn"
import {
  isFailure,
  messageText,
  type Section,
  type Translate,
} from "./panel.ts"

/**
 * One numbered section of the event panel. Its header folds it; nothing
 * else opens or closes it (DESIGN.md: "Nothing reorganises itself").
 */
export function PanelSection({
  id,
  index,
  title,
  open,
  summary,
  tools,
  onToggle,
  children,
}: {
  id: Section
  index: number
  title: string
  open: boolean
  /** Muted text at the header's right; the picks header always shows it. */
  summary: string | null
  /** Buttons in the header (undo/redo), outside the fold toggle. */
  tools?: ReactNode
  onToggle: () => void
  children: ReactNode
}) {
  return (
    <section
      data-section={id}
      data-section-open={open ? "true" : "false"}
      className="shrink-0 border-b"
    >
      <div className="flex h-6 min-w-0 items-center gap-1 pr-1">
        <button
          type="button"
          data-ui="control"
          data-section-header={id}
          aria-expanded={open}
          className="flex h-full min-w-0 flex-1 items-center gap-1.5 pl-1.5 text-left hover:bg-raised"
          onClick={onToggle}
        >
          {open ? (
            <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
          ) : (
            <ChevronRightIcon className="size-3 shrink-0 text-muted-foreground" />
          )}
          <span className="shrink-0 font-mono text-dim">{index}</span>
          <span className="shrink-0 font-medium">{title}</span>
          {summary ? (
            <span
              data-section-summary
              title={summary}
              className="ml-auto min-w-0 truncate pl-2 font-mono text-[11px] text-muted-foreground tabular-nums"
            >
              {summary}
            </span>
          ) : null}
        </button>
        {tools ? (
          <div className="flex shrink-0 items-center">{tools}</div>
        ) : null}
      </div>
      {open ? (
        <div className="flex min-w-0 flex-col gap-1.5 px-2 pt-0.5 pb-2">
          {children}
        </div>
      ) : null}
    </section>
  )
}

/**
 * A section's action. `primary` draws the panel's one solid accent button;
 * `running` puts a spinner before the label. A disabled button carries its
 * reason as the tooltip; `ReasonLine` prints it under the button.
 */
export function ActionButton({
  label,
  primary,
  running = false,
  disabled,
  reason,
  title,
  data,
  onClick,
}: {
  label: string
  primary: boolean
  running?: boolean
  disabled: boolean
  reason: string | null
  title?: string
  data: string
  onClick: () => void
}) {
  return (
    <Button
      size="xs"
      variant={primary ? "default" : "outline"}
      data-ui="control"
      data-action={data}
      data-primary={primary ? "" : undefined}
      data-running={running ? "" : undefined}
      disabled={disabled}
      title={disabled && reason ? reason : title}
      onClick={onClick}
    >
      {running ? <Spinner /> : null}
      {label}
    </Button>
  )
}

/** Why the action above is disabled, on one muted line. */
export function ReasonLine({
  reason,
  data,
}: {
  reason: string | null
  data: string
}) {
  if (!reason) {
    return null
  }
  return (
    <p
      data-ui="label"
      data-disabled-reason={data}
      className="max-w-full text-[11px] break-words text-muted-foreground"
    >
      {reason}
    </p>
  )
}

/** A compact single-choice menu with a check on the current value. */
export function ChoiceMenu({
  value,
  choices,
  disabled,
  title,
  data,
  onChange,
}: {
  value: string
  choices: readonly { value: string; label: string }[]
  disabled: boolean
  title?: string
  data?: string
  onChange: (value: string) => void
}) {
  const label = choices.find((choice) => choice.value === value)?.label ?? value
  return (
    <Menu.Root>
      <Menu.Trigger
        data-ui="control"
        data-choice={data}
        data-value={value}
        disabled={disabled}
        title={title}
        className="inline-flex h-[22px] min-w-0 items-center gap-1 rounded-[3px] border px-1.5 hover:bg-raised disabled:pointer-events-none disabled:opacity-50"
      >
        <span className="min-w-0 truncate">{label}</span>
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-50" align="start" sideOffset={2}>
          <Menu.Popup className={MENU_POPUP}>
            {choices.map((choice) => (
              <Menu.Item
                key={choice.value}
                data-choice-item={choice.value}
                className={MENU_ITEM}
                onClick={() => onChange(choice.value)}
              >
                <span className="flex w-3 justify-center">
                  {choice.value === value ? (
                    <CheckIcon className="size-3" />
                  ) : null}
                </span>
                {choice.label}
              </Menu.Item>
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
  className,
}: {
  message: MessageView | null
  t: Translate
  className?: string
}) {
  const text = messageText(message, t)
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
        "max-w-full cursor-text text-[11px] [overflow-wrap:anywhere] select-text",
        failed ? "text-danger" : "text-foreground",
        className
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
      <p data-ui="label" className="min-w-0 flex-1 text-[11px] break-words">
        {text}
      </p>
      {children}
    </div>
  )
}

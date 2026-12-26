import { useCallback, useEffect, useRef, useState } from "react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import { fill } from "@/i18n/index.ts"
import {
  useActions,
  useEngine,
  useEventActions,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import type { ConfirmAction } from "@/state/workspace.ts"
import type { AutoEventItem, EventCommand } from "@/engine/client.ts"
import { dirtyNumbers } from "@/event/list.ts"
import {
  depthText,
  magnitudeBadge,
  originStamp,
  picksText,
  placeText,
} from "@/monitor/format.ts"
import { ModalShell } from "./ModalShell.tsx"

/** Every confirm dialog's 取消. */
function CancelButton({
  disabled,
  onCancel,
}: {
  disabled?: boolean
  onCancel?: () => void
}) {
  const { t } = useLocale()
  const actions = useActions()
  return (
    <Button
      data-ui="control"
      data-confirm="cancel"
      size="xs"
      variant="ghost"
      disabled={disabled}
      onClick={onCancel ?? actions.closeModal}
    >
      {t("confirm.cancel")}
    </Button>
  )
}

/** The question before a remove or clear that would lose unsaved edits. */
export function ConfirmDiscard({ then }: { then: ConfirmAction }) {
  const actions = useActions()
  const events = useEventActions()
  const proceed = useCallback(() => {
    events.send(then)
    actions.closeModal()
  }, [actions, events, then])
  return (
    <UnsavedDialog
      removed={then.kind === "remove_event" ? then.id : null}
      saveKey="confirm.save_continue"
      proceed={proceed}
    />
  )
}

/**
 * The question before the review desk closes with unsaved events, asked by
 * the shell (`close_requested`). The answer goes back to it: it closes the
 * window, and quits when that is what the user asked for.
 */
export function ConfirmCloseDesk() {
  const actions = useActions()
  const engine = useEngine()
  const answer = useCallback(
    (close: boolean) => {
      void engine.answerClose(close).catch(() => undefined)
      actions.closeModal()
    },
    [actions, engine]
  )
  const proceed = useCallback(() => answer(true), [answer])
  const cancel = useCallback(() => answer(false), [answer])
  return (
    <UnsavedDialog
      removed={null}
      saveKey="confirm.save_close"
      proceed={proceed}
      cancel={cancel}
    />
  )
}

/**
 * `事件 #n 有未儲存的變更。` before `proceed` loses them: of the event
 * `removed`, or of every event when null. 儲存後繼續 saves each of those
 * events (selecting it first when it is not current, and going back to the
 * current one after a remove), waits until none is dirty, then proceeds.
 * 捨棄 proceeds at once.
 */
function UnsavedDialog({
  removed,
  saveKey,
  proceed,
  cancel,
}: {
  removed: string | null
  saveKey: string
  proceed: () => void
  cancel?: () => void
}) {
  const { t } = useLocale()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const [saving, setSaving] = useState(false)
  const ids = removed === null ? null : [removed]
  const numbers = dirtyNumbers(event, ids)
  const message = event?.message ?? null
  const unsaved = numbers.length > 0
  const text = fill(
    t(numbers.length > 1 ? "confirm.unsaved_many" : "confirm.unsaved_one"),
    {
      events: numbers
        .map((number) => `#${number}`)
        .join(t("confirm.separator")),
    }
  )
  // The text stays as it was asked, while the saves clear the dirty flags.
  const [shown] = useState(text)

  // Once: an effect may run again before the dialog is gone.
  const done = useRef(false)
  const finish = useCallback(() => {
    if (!done.current) {
      done.current = true
      proceed()
    }
  }, [proceed])
  useEffect(() => {
    if (!unsaved) {
      finish()
    }
  }, [finish, unsaved])

  const save = () => {
    if (!event) {
      return
    }
    setSaving(true)
    const current = event.current_id
    const targets = event.events.filter(
      (item) =>
        (ids === null || ids.includes(item.id)) &&
        (item.dirty || (item.id === current && event.dirty))
    )
    const cmds: EventCommand[] = []
    for (const item of targets) {
      if (item.id !== current) {
        cmds.push({ type: "select_event", id: item.id })
      }
      cmds.push({ type: "save_event" })
    }
    const away = targets.some((item) => item.id !== current)
    if (removed !== null && away && removed !== current) {
      cmds.push({ type: "select_event", id: current })
    }
    void events.sequence(cmds)
  }

  return (
    <ModalShell kind="confirm" title={t("confirm.title")} onClose={cancel}>
      <p data-confirm-text>{shown}</p>
      {saving && message ? (
        <p
          data-ui="label"
          className="mt-2 text-ui-sm break-words text-muted-foreground"
        >
          {fill(t(message.key), message.args)}
        </p>
      ) : null}
      <div className="mt-4 flex items-center justify-end gap-1">
        <CancelButton onCancel={cancel} />
        <Button
          data-ui="control"
          data-confirm="discard"
          size="xs"
          variant="destructive"
          disabled={saving}
          onClick={finish}
        >
          {t("confirm.discard")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="save"
          size="xs"
          variant="default"
          disabled={saving}
          onClick={save}
        >
          {saving ? <Spinner /> : null}
          {t(saveKey)}
        </Button>
      </div>
    </ModalShell>
  )
}

export function ConfirmDeleteAuto({ event }: { event: AutoEventItem }) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const engine = useEngine()
  const [deleting, setDeleting] = useState(false)
  // Another dialog may have taken the place of this one meanwhile.
  const shown = useRef(true)
  useEffect(() => {
    shown.current = true
    return () => {
      shown.current = false
    }
  }, [])

  const confirm = () => {
    setDeleting(true)
    void engine
      .monitor({ type: "monitor_delete", id: event.id })
      .catch(() => undefined)
      .finally(() => {
        if (shown.current) {
          actions.closeModal()
        }
      })
  }

  return (
    <ModalShell kind="delete_auto" title={t("monitor.delete_title")}>
      <p data-confirm-text>{t("monitor.delete_body")}</p>
      <div className="mt-2 rounded-[2px] border bg-raised/60 px-2 py-1.5 font-mono text-ui-sm">
        <div className="flex items-center gap-2">
          <span className="font-medium text-foreground">
            {magnitudeBadge(event)}
          </span>
          <span className="text-muted-foreground">
            {originStamp(event.origin.time, offsetSeconds)}
          </span>
          <span className="ml-auto text-muted-foreground">
            r{event.revision}
          </span>
        </div>
        <div className="mt-0.5 flex items-center justify-between gap-2 text-muted-foreground">
          <span className="truncate">{placeText(event)}</span>
          <span className="shrink-0">
            {depthText(event.origin.depth_km)} · {picksText(event)}
          </span>
        </div>
      </div>
      <div className="mt-4 flex items-center justify-end gap-1">
        <CancelButton disabled={deleting} />
        <Button
          data-ui="control"
          data-confirm="delete"
          size="xs"
          variant="destructive"
          disabled={deleting}
          onClick={confirm}
        >
          {t("monitor.delete_confirm")}
        </Button>
      </div>
    </ModalShell>
  )
}

export function ConfirmAutoPick({
  manualCount,
  cmd,
}: {
  manualCount: number
  cmd: EventCommand
}) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()

  const confirm = () => {
    actions.closeModal()
    void events.sequence([{ type: "clear_workspace" }, cmd])
  }

  return (
    <ModalShell kind="confirm_autopick" title={t("confirm.autopick_title")}>
      <p data-confirm-text className="leading-relaxed text-muted-foreground">
        {fill(t("confirm.autopick_body"), { n: String(manualCount) })}
      </p>
      <div className="mt-4 flex items-center justify-end gap-1.5">
        <CancelButton />
        <Button
          data-ui="control"
          data-confirm="autopick"
          size="xs"
          variant="destructive"
          onClick={confirm}
        >
          {t("confirm.autopick_confirm")}
        </Button>
      </div>
    </ModalShell>
  )
}

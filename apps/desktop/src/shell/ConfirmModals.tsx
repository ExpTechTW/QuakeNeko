import { useEffect, useState } from "react"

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

/**
 * `事件 #n 有未儲存的變更。` before a remove or clear that would lose them.
 * 儲存後繼續 saves each of those events (selecting it first when it is not
 * current, and going back to the current one after a remove), waits until
 * none is dirty, then runs the action. 捨棄 runs it at once.
 */
export function ConfirmDiscard({ then }: { then: ConfirmAction }) {
  const { t } = useLocale()
  const actions = useActions()
  const events = useEventActions()
  const event = useSessionSelector((state) => state.event)
  const [saving, setSaving] = useState(false)
  const ids = then.kind === "remove_event" ? [then.id] : null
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

  useEffect(() => {
    if (saving && !unsaved) {
      events.send(then)
      actions.closeModal()
    }
  }, [actions, events, saving, then, unsaved])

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
    if (then.kind === "remove_event" && away && then.id !== current) {
      cmds.push({ type: "select_event", id: current })
    }
    void events.sequence(cmds)
  }

  return (
    <ModalShell kind="confirm" title={t("confirm.title")}>
      <p data-confirm-text>{shown}</p>
      {saving && message ? (
        <p
          data-ui="label"
          className="mt-2 text-[11px] break-words text-muted-foreground"
        >
          {fill(t(message.key), message.args)}
        </p>
      ) : null}
      <div className="mt-4 flex items-center justify-end gap-1">
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
        <Button
          data-ui="control"
          data-confirm="discard"
          size="xs"
          variant="destructive"
          disabled={saving}
          onClick={() => {
            events.send(then)
            actions.closeModal()
          }}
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
          {t("confirm.save_continue")}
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

  const confirm = () => {
    setDeleting(true)
    void engine
      .monitor({ type: "monitor_delete", id: event.id })
      .catch(() => undefined)
      .finally(() => {
        actions.closeModal()
      })
  }

  return (
    <ModalShell kind="delete_auto" title={t("monitor.delete_title")}>
      <p data-confirm-text>{t("monitor.delete_body")}</p>
      <div className="mt-2 rounded-[2px] border bg-raised/60 px-2 py-1.5 font-mono text-[11px]">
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
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          disabled={deleting}
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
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
        <Button
          data-ui="control"
          data-confirm="cancel"
          size="xs"
          variant="ghost"
          onClick={() => actions.closeModal()}
        >
          {t("confirm.cancel")}
        </Button>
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

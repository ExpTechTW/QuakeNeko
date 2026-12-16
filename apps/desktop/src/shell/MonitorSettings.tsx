import { useEffect, useRef, useState, type ReactNode } from "react"
import { ChevronDownIcon, ChevronRightIcon, Volume2Icon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import type {
  MessageView,
  MonitorLimits,
  MonitorSettings,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { playTone } from "@/monitor/alert.ts"
import {
  checkExclude,
  checkStep,
  checkThreshold,
  checkWindow,
  excludeText,
  type Checked,
} from "@/monitor/settings.ts"
import { useConfig } from "@/state/config.ts"
import { useLocale, useMonitor } from "@/state/provider.tsx"
import { cn } from "cn"

type Field = "threshold" | "step" | "window" | "exclude"

const FIELDS: readonly Field[] = ["threshold", "step", "window", "exclude"]

interface Texts {
  threshold: string
  step: string
  window: string
  exclude: string
}

function textsOf(settings: MonitorSettings): Texts {
  return {
    threshold: String(settings.notify_magnitude),
    step: String(settings.step_s),
    window: String(settings.window_s),
    exclude: excludeText(settings.exclude),
  }
}

function errorOf<T>(checked: Checked<T>): MessageView | null {
  return "error" in checked ? checked.error : null
}

/**
 * Every text field checked against the engine's `limits`; the settings they
 * make when all are valid.
 */
function draftOf(
  texts: Texts,
  settings: MonitorSettings,
  limits: MonitorLimits
): { errors: Record<Field, MessageView | null>; next: MonitorSettings | null } {
  const threshold = checkThreshold(texts.threshold, limits)
  const step = checkStep(texts.step, limits)
  const window = checkWindow(
    texts.window,
    "value" in step ? step.value : settings.step_s,
    limits
  )
  const exclude = checkExclude(texts.exclude)
  const errors = {
    threshold: errorOf(threshold),
    step: errorOf(step),
    window: errorOf(window),
    exclude: errorOf(exclude),
  }
  if (
    !("value" in threshold) ||
    !("value" in step) ||
    !("value" in window) ||
    !("value" in exclude)
  ) {
    return { errors, next: null }
  }
  return {
    errors,
    next: {
      ...settings,
      notify_magnitude: threshold.value,
      step_s: step.value,
      window_s: window.value,
      exclude: exclude.value,
    },
  }
}

/**
 * Settings, 自動監測 (docs/DESIGN.md, "Auto monitor"): autostart, alert
 * threshold, sound, and under 進階 the cycle, the association window and the
 * excluded stations. Text fields apply on Enter, on leaving the field and
 * when the dialog closes, and only when every field is valid; an invalid one
 * says why under it, with the engine's ranges (docs/STATE.md R6). A field
 * not edited here follows the stored settings, so a change from another
 * window is shown and never sent back stale.
 */
export function MonitorSettingsSection({
  embedded = false,
}: {
  embedded?: boolean
} = {}) {
  const { t } = useLocale()
  const { settings, setSettings } = useMonitor()
  const limits = useConfig((view) => view.limits.monitor)
  const [texts, setTexts] = useState<Texts>(() => textsOf(settings))
  const [advanced, setAdvanced] = useState(false)
  const draft = draftOf(texts, settings, limits)

  // The stored text of each field when it was last followed: a field that
  // still shows it was not edited, and takes the new stored value.
  const followed = useRef(texts)
  useEffect(() => {
    const prev = followed.current
    const next = textsOf(settings)
    followed.current = next
    setTexts((current) => {
      let out = current
      for (const field of FIELDS) {
        if (current[field] === prev[field] && current[field] !== next[field]) {
          out = { ...out, [field]: next[field] }
        }
      }
      return out
    })
  }, [settings])

  const commit = () => {
    if (draft.next) {
      setSettings(draft.next)
    }
  }
  // Closing the dialog (Esc, ✕) unmounts the fields without a blur.
  const commitRef = useRef(commit)
  commitRef.current = commit
  useEffect(() => () => commitRef.current(), [])

  const edit = (field: Field) => ({
    value: texts[field],
    "aria-invalid": draft.errors[field] !== null,
    onChange: (change: { target: { value: string } }) => {
      const value = change.target.value
      setTexts((current) => ({ ...current, [field]: value }))
    },
    onBlur: commit,
    onKeyDown: (key: { key: string }) => {
      if (key.key === "Enter") {
        commit()
      }
    },
  })

  return (
    <section
      data-monitor-settings
      className={embedded ? "" : "mt-3 border-t pt-3"}
    >
      {embedded ? null : (
        <SectionLabel data-ui="label">{t("settings.monitor")}</SectionLabel>
      )}
      <Check
        id="autostart"
        checked={settings.autostart}
        label={t("settings.monitor_autostart")}
        onChange={(autostart) => setSettings({ ...settings, autostart })}
      />
      <div className="mt-1 flex min-w-0 items-center gap-2">
        <label
          data-ui="label"
          htmlFor="monitor-threshold"
          className="shrink-0"
          title={t("settings.monitor_threshold_tip")}
        >
          {t("settings.monitor_threshold")}
        </label>
        <Input
          id="monitor-threshold"
          data-ui="control"
          data-monitor-setting="threshold"
          type="number"
          inputMode="decimal"
          step={0.1}
          min={limits.notify_magnitude[0]}
          max={limits.notify_magnitude[1]}
          className={cn(
            "w-20 font-mono",
            draft.errors.threshold && "border-danger"
          )}
          title={t("settings.monitor_threshold_tip")}
          {...edit("threshold")}
        />
      </div>
      <FieldError field="threshold" error={draft.errors.threshold} />
      <div className="flex items-center gap-2">
        <Check
          id="sound"
          checked={settings.sound}
          label={t("settings.monitor_sound")}
          onChange={(sound) => setSettings({ ...settings, sound })}
        />
        <Button
          type="button"
          data-ui="control"
          data-monitor-test-sound
          size="xs"
          variant="ghost"
          className="h-[calc(var(--control-h)-2px)] gap-1 px-1.5 text-ui-sm text-muted-foreground hover:text-foreground"
          onClick={() => playTone("alert")}
        >
          <Volume2Icon className="size-3" />
          {t("settings.monitor_sound_test")}
        </Button>
      </div>
      <Check
        id="popup"
        checked={settings.popup}
        label={t("settings.monitor_popup")}
        onChange={(popup) => setSettings({ ...settings, popup })}
      />
      <p className="pl-5 text-micro text-muted-foreground">
        {t("settings.monitor_popup_tip")}
      </p>
      <button
        type="button"
        tabIndex={0}
        data-ui="control"
        data-monitor-advanced
        aria-expanded={advanced}
        className="mt-1 flex h-(--control-h) items-center gap-1 rounded-[3px] pr-1 text-muted-foreground hover:text-foreground"
        onClick={() => setAdvanced((open) => !open)}
      >
        {advanced ? (
          <ChevronDownIcon className="size-3" />
        ) : (
          <ChevronRightIcon className="size-3" />
        )}
        {t("settings.monitor_advanced")}
      </button>
      {advanced ? (
        <div className="mt-1 flex flex-col gap-1 pl-4">
          <Row
            field="step"
            label={t("settings.monitor_step")}
            error={draft.errors.step}
          >
            <Input
              id="monitor-step"
              data-ui="control"
              data-monitor-setting="step"
              type="number"
              inputMode="numeric"
              step={1}
              className={cn(
                "w-20 font-mono",
                draft.errors.step && "border-danger"
              )}
              {...edit("step")}
            />
          </Row>
          <Row
            field="window"
            label={t("settings.monitor_window")}
            error={draft.errors.window}
          >
            <Input
              id="monitor-window"
              data-ui="control"
              data-monitor-setting="window"
              type="number"
              inputMode="numeric"
              step={1}
              className={cn(
                "w-20 font-mono",
                draft.errors.window && "border-danger"
              )}
              {...edit("window")}
            />
          </Row>
          <label
            data-ui="label"
            htmlFor="monitor-exclude"
            className="mt-1 text-muted-foreground"
          >
            {t("settings.monitor_exclude")}
          </label>
          <Input
            id="monitor-exclude"
            data-ui="control"
            data-monitor-setting="exclude"
            placeholder="TW.NACB, IU.TATO"
            className={cn("font-mono", draft.errors.exclude && "border-danger")}
            {...edit("exclude")}
          />
          {draft.errors.exclude ? (
            <FieldError field="exclude" error={draft.errors.exclude} />
          ) : (
            <p data-ui="label" className="text-ui-sm text-muted-foreground">
              {t("settings.monitor_exclude_hint")}
            </p>
          )}
        </div>
      ) : null}
    </section>
  )
}

function Check({
  id,
  checked,
  label,
  onChange,
}: {
  id: string
  checked: boolean
  label: string
  onChange: (checked: boolean) => void
}) {
  return (
    <label
      data-ui="control"
      className="mt-1 flex h-(--control-h) w-fit items-center gap-1.5"
    >
      <input
        type="checkbox"
        data-monitor-setting={id}
        className="size-3 accent-[var(--accent)]"
        checked={checked}
        onChange={(change) => onChange(change.target.checked)}
      />
      {label}
    </label>
  )
}

function Row({
  field,
  label,
  error,
  children,
}: {
  field: Field
  label: string
  error: MessageView | null
  children: ReactNode
}) {
  return (
    <div className="flex min-w-0 flex-col">
      <div className="flex min-w-0 items-center gap-2">
        <label
          data-ui="label"
          htmlFor={`monitor-${field}`}
          className="w-32 shrink-0 text-muted-foreground"
        >
          {label}
        </label>
        {children}
      </div>
      <FieldError field={field} error={error} />
    </div>
  )
}

function FieldError({
  field,
  error,
}: {
  field: Field
  error: MessageView | null
}) {
  const { t } = useLocale()
  if (!error) {
    return null
  }
  return (
    <p
      data-ui="label"
      data-monitor-error-for={field}
      role="alert"
      className="mt-0.5 text-ui-sm break-words text-danger"
    >
      {fill(t(error.key), error.args)}
    </p>
  )
}

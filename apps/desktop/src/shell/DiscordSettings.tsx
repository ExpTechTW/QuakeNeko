import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import {
  CheckCircle2Icon,
  EyeIcon,
  EyeOffIcon,
  LockKeyholeIcon,
  PlusIcon,
  SendIcon,
  Trash2Icon,
  XCircleIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { DiscordLimits, ImageTheme, UpdateMode } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { configActions, configMirror, useConfig } from "@/state/config.ts"
import {
  canAddWebhook,
  errorText,
  NO_DISCORD_ERRORS,
  newRow,
  rowsOf,
  saveWebhooks,
  settingsProblems,
  syncRows,
  testTarget,
  type DiscordErrors,
  type DiscordOption,
  type FieldError,
  type FieldErrorKind,
  type RowErrors,
  type WebhookDraft,
  type WebhookField,
  type WebhooksPatch,
} from "@/state/discord.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { Label } from "./ModalShell.tsx"

/** Each update mode's name and one-line hint, listed literally so the keys stay findable. */
const UPDATE_MODES: { mode: UpdateMode; label: string; hint: string }[] = [
  { mode: "new", label: "discord.mode_new", hint: "discord.mode_new_hint" },
  { mode: "edit", label: "discord.mode_edit", hint: "discord.mode_edit_hint" },
]

const IMAGE_THEMES: { theme: ImageTheme; label: string }[] = [
  { theme: "dark", label: "settings.theme_dark" },
  { theme: "light", label: "settings.theme_light" },
]

const ERROR_TEXT: Record<FieldErrorKind, string> = {
  url: "discord.error_url",
  duplicate: "discord.error_duplicate",
  label: "discord.error_label",
  magnitude: "discord.error_magnitude",
}

/** A test message in flight, sent, or refused with the engine's text. */
type TestState =
  { state: "busy" } | { state: "ok" } | { state: "error"; text: string }

function without<T>(record: Record<string, T>, key: string): Record<string, T> {
  if (!(key in record)) {
    return record
  }
  const { [key]: _gone, ...rest } = record
  return rest
}

/** The stored webhooks as the mirror holds them now. */
function storedWebhooks() {
  return configMirror.getState().view.discord.webhooks
}

/**
 * Settings → Discord 通知: the webhooks the live monitor's automatic
 * reports go to, how later reports reach them, and the report image's
 * theme. The engine owns the section (`ConfigView.discord`). Text fields
 * save on Enter, on leaving the field and when the dialog closes; the
 * switch, delete and the two choices save at once (as the other sections
 * do). A row the engine refuses keeps its draft and shows the error at its
 * field, and the rest of the list still saves (`saveWebhooks`).
 */
export function DiscordSettingsSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const config = useMemo(() => configActions(engine), [engine])
  const discord = useConfig((view) => view.discord)
  const limits = useConfig((view) => view.limits.discord)
  const stored = discord.webhooks

  const [rows, setRowsState] = useState<readonly WebhookDraft[]>(() =>
    rowsOf(stored)
  )
  // The latest rows, for saves that run after this render.
  const rowsRef = useRef(rows)
  const setRows = useCallback(
    (change: (rows: readonly WebhookDraft[]) => readonly WebhookDraft[]) => {
      const next = change(rowsRef.current)
      if (next !== rowsRef.current) {
        rowsRef.current = next
        setRowsState(next)
      }
    },
    []
  )
  const [errors, setErrors] = useState<DiscordErrors>(NO_DISCORD_ERRORS)
  const [tests, setTests] = useState<Record<string, TestState>>({})
  /** The row just added, whose URL field takes the focus. */
  const [focusId, setFocusId] = useState<string | null>(null)

  // The list last sent: when the store comes back with it, it was this
  // page's own save, not another window's change.
  const sent = useRef<WebhooksPatch | null>(null)
  useEffect(() => {
    setRows((current) => syncRows(current, stored, sent.current))
  }, [stored, setRows])

  // Saves run one after another, each from the rows as they are then.
  const queue = useRef<Promise<void>>(Promise.resolve())
  const save = useCallback((): Promise<void> => {
    const run = queue.current.then(async () => {
      const found = await saveWebhooks(
        rowsRef.current,
        storedWebhooks,
        (webhooks) => config.set("discord", { webhooks }),
        (patch) => {
          sent.current = patch
        }
      )
      setErrors((prev) => ({ ...found, options: prev.options }))
    })
    queue.current = run
    return run
  }, [config])
  // Closing the dialog (Esc, ✕) unmounts the fields without a blur.
  const saveRef = useRef(save)
  saveRef.current = save
  useEffect(() => () => void saveRef.current(), [])

  const edit = (id: string, patch: Partial<WebhookDraft>) =>
    setRows((current) =>
      current.map((row) => (row.id === id ? { ...row, ...patch } : row))
    )

  const remove = (id: string) => {
    setRows((current) => current.filter((row) => row.id !== id))
    setTests((prev) => without(prev, id))
    void save()
  }

  const add = () => {
    const row = newRow()
    setRows((current) =>
      canAddWebhook(current, limits.max_webhooks) ? [...current, row] : current
    )
    setFocusId(row.id)
  }

  const runTest = async (id: string) => {
    setTests((prev) => ({ ...prev, [id]: { state: "busy" } }))
    await save()
    const row = rowsRef.current.find((item) => item.id === id)
    const target = row ? testTarget(row, storedWebhooks()) : null
    if (!target) {
      setTests((prev) => without(prev, id))
      return
    }
    try {
      await config.discordTest(target)
      setTests((prev) => ({ ...prev, [id]: { state: "ok" } }))
    } catch (error) {
      setTests((prev) => ({
        ...prev,
        [id]: { state: "error", text: errorText(error) },
      }))
    }
  }

  const setOption = (
    option: DiscordOption,
    patch: { update_mode: UpdateMode } | { image_theme: ImageTheme }
  ) => {
    config.set("discord", patch).then(
      () =>
        setErrors((prev) => ({
          ...prev,
          options: { ...prev.options, [option]: undefined },
        })),
      (error: unknown) => {
        const problem = settingsProblems(error, "discord").find(
          (item) => item.path === option
        )
        const text = problem?.message ?? errorText(error)
        setErrors((prev) => ({
          ...prev,
          options: { ...prev.options, [option]: text },
        }))
      }
    )
  }

  const atMax = !canAddWebhook(rows, limits.max_webhooks)
  const maxText = fill(t("discord.add_max"), {
    max: String(limits.max_webhooks),
  })

  return (
    <section data-discord-settings>
      <div className="flex items-center justify-between gap-2">
        <Label>{t("discord.webhooks")}</Label>
        <span
          data-discord-count
          title={maxText}
          className="font-mono text-micro text-muted-foreground tabular-nums"
        >
          {rows.length}/{limits.max_webhooks}
        </span>
      </div>
      <p className="mt-0.5 text-ui-sm text-muted-foreground">
        {t("discord.intro")}
      </p>
      {errors.other.map((text) => (
        <p
          key={text}
          data-ui="label"
          data-discord-error-for="webhooks"
          role="alert"
          className="mt-1 text-ui-sm break-words text-danger"
        >
          {text}
        </p>
      ))}
      <div data-discord-webhooks className="mt-2 flex flex-col gap-1.5">
        {rows.length === 0 ? (
          <p
            data-discord-empty
            className="rounded-[3px] border border-dashed py-2.5 text-center text-ui-sm text-muted-foreground"
          >
            {t("discord.empty")}
          </p>
        ) : (
          rows.map((row, index) => (
            <WebhookRow
              key={row.id}
              row={row}
              index={index}
              limits={limits}
              errors={errors.rows[row.id]}
              test={tests[row.id] ?? null}
              autoFocus={row.id === focusId}
              onEdit={(patch) => {
                edit(row.id, patch)
                if (
                  patch.url !== undefined &&
                  tests[row.id]?.state !== "busy"
                ) {
                  setTests((prev) => without(prev, row.id))
                }
              }}
              onCommit={() => void save()}
              onToggle={() => {
                edit(row.id, { enabled: !row.enabled })
                void save()
              }}
              onTest={() => void runTest(row.id)}
              onRemove={() => remove(row.id)}
            />
          ))
        )}
      </div>
      <div className="mt-2 flex items-start justify-between gap-3">
        <p
          data-discord-secret
          className="flex min-w-0 items-start gap-1.5 text-ui-sm text-muted-foreground"
        >
          <LockKeyholeIcon className="mt-0.5 size-3 shrink-0" />
          <span>{t("discord.secret_hint")}</span>
        </p>
        <Button
          data-ui="control"
          data-discord-add
          size="xs"
          variant="outline"
          className="shrink-0 gap-1"
          disabled={atMax}
          title={atMax ? maxText : undefined}
          onClick={add}
        >
          <PlusIcon className="size-3" />
          {t("discord.add")}
        </Button>
      </div>

      <div className="mt-4 border-t pt-3">
        <Label>{t("discord.update_mode")}</Label>
        <Segmented<UpdateMode>
          aria-label={t("discord.update_mode")}
          data-discord-update-mode={discord.update_mode}
          value={discord.update_mode}
          className="mt-1.5 grid grid-cols-2 gap-1.5"
        >
          {UPDATE_MODES.map((item) => (
            <SegmentedItem
              key={item.mode}
              value={item.mode}
              plain
              data-ui="control"
              data-discord-mode={item.mode}
              onClick={() =>
                setOption("update_mode", { update_mode: item.mode })
              }
              className={(pressed) =>
                cn(
                  "flex flex-col gap-0.5 rounded-[3px] border px-2 py-1.5 text-left transition-colors",
                  pressed
                    ? "border-accent bg-secondary/70 text-foreground"
                    : "border-border bg-background/40 text-muted-foreground hover:bg-raised hover:text-foreground"
                )
              }
            >
              <span className="text-ui-sm font-medium">{t(item.label)}</span>
              <span className="text-micro text-muted-foreground">
                {t(item.hint)}
              </span>
            </SegmentedItem>
          ))}
        </Segmented>
        <OptionError option="update_mode" text={errors.options.update_mode} />
      </div>

      <div className="mt-4 border-t pt-3">
        <Label>{t("discord.image_theme")}</Label>
        <Segmented<ImageTheme>
          aria-label={t("discord.image_theme")}
          data-discord-image-theme={discord.image_theme}
          value={discord.image_theme}
          className="mt-1 flex flex-wrap gap-1"
        >
          {IMAGE_THEMES.map((item) => (
            <SegmentedItem
              key={item.theme}
              value={item.theme}
              data-ui="control"
              data-discord-theme={item.theme}
              onClick={() =>
                setOption("image_theme", { image_theme: item.theme })
              }
            >
              {t(item.label)}
            </SegmentedItem>
          ))}
        </Segmented>
        <OptionError option="image_theme" text={errors.options.image_theme} />
      </div>
    </section>
  )
}

/**
 * One webhook: name, threshold, the enabled switch, 測試 and delete on the
 * first line; the URL, masked unless revealed, on the second; then its
 * errors and the last test's result.
 */
function WebhookRow({
  row,
  index,
  limits,
  errors,
  test,
  autoFocus,
  onEdit,
  onCommit,
  onToggle,
  onTest,
  onRemove,
}: {
  row: WebhookDraft
  index: number
  limits: DiscordLimits
  errors: RowErrors | undefined
  test: TestState | null
  autoFocus: boolean
  onEdit: (patch: Partial<WebhookDraft>) => void
  onCommit: () => void
  onToggle: () => void
  onTest: () => void
  onRemove: () => void
}) {
  const { t } = useLocale()
  const [revealed, setRevealed] = useState(false)
  const busy = test?.state === "busy"
  const commitOn = {
    onBlur: onCommit,
    onKeyDown: (key: { key: string }) => {
      if (key.key === "Enter") {
        onCommit()
      }
    },
  }
  const magnitudeId = `${row.id}-magnitude`
  return (
    <div
      data-discord-webhook={index}
      data-discord-enabled={row.enabled}
      className="flex flex-col gap-1 rounded-[3px] border border-border/35 bg-panel/25 px-2 py-1.5"
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <Input
          data-ui="control"
          data-discord-field="label"
          aria-label={t("discord.label")}
          aria-invalid={errors?.label !== undefined}
          placeholder={t("discord.label_placeholder")}
          maxLength={limits.max_label_chars}
          className={cn("min-w-0 flex-1", errors?.label && "border-danger")}
          value={row.label}
          onChange={(change) => onEdit({ label: change.target.value })}
          {...commitOn}
        />
        <label
          data-ui="label"
          htmlFor={magnitudeId}
          className="shrink-0 text-ui-sm text-muted-foreground"
          title={t("discord.min_magnitude_tip")}
        >
          {t("discord.min_magnitude")}
        </label>
        <Input
          id={magnitudeId}
          data-ui="control"
          data-discord-field="min_magnitude"
          type="number"
          inputMode="decimal"
          step={0.1}
          min={limits.min_magnitude[0]}
          max={limits.min_magnitude[1]}
          aria-invalid={errors?.min_magnitude !== undefined}
          title={t("discord.min_magnitude_tip")}
          className={cn(
            "w-16 shrink-0 font-mono",
            errors?.min_magnitude && "border-danger"
          )}
          value={row.magnitude}
          onChange={(change) => onEdit({ magnitude: change.target.value })}
          {...commitOn}
        />
        <button
          type="button"
          tabIndex={0}
          role="switch"
          aria-checked={row.enabled}
          data-ui="control"
          data-discord-field="enabled"
          onClick={onToggle}
          className="flex shrink-0 cursor-pointer items-center gap-1.5 rounded-[3px] px-1.5 py-0.5 text-micro text-muted-foreground transition-colors hover:bg-panel/80 hover:text-foreground"
        >
          <span>{t("discord.enabled")}</span>
          <span
            aria-hidden="true"
            className={cn(
              "relative inline-flex h-3.5 w-6 shrink-0 items-center rounded-full border transition-colors",
              row.enabled
                ? "border-accent/60 bg-accent/80"
                : "border-border bg-panel"
            )}
          >
            <span
              className={cn(
                "block size-2.5 rounded-full bg-background transition-transform",
                row.enabled ? "translate-x-2.5" : "translate-x-0.5"
              )}
            />
          </span>
        </button>
        <Button
          data-ui="control"
          data-discord-test
          size="xs"
          variant="outline"
          className="shrink-0 gap-1"
          aria-busy={busy}
          disabled={busy || row.url.trim() === ""}
          title={t("discord.test_tip")}
          onClick={onTest}
        >
          {busy ? (
            <Spinner className="size-3" />
          ) : (
            <SendIcon className="size-3" />
          )}
          {t("discord.test")}
        </Button>
        <Button
          data-ui="control"
          data-discord-delete
          size="icon-xs"
          variant="ghost"
          aria-label={t("discord.delete")}
          title={t("discord.delete")}
          className="text-muted-foreground hover:text-danger"
          onClick={onRemove}
        >
          <Trash2Icon className="size-3" />
        </Button>
      </div>
      <FieldErrors
        errors={errors}
        fields={["label", "min_magnitude"]}
        limits={limits}
      />
      <div className="flex min-w-0 items-center gap-1">
        <Input
          data-ui="control"
          data-discord-field="url"
          type={revealed ? "text" : "password"}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          autoFocus={autoFocus}
          aria-label={t("discord.url")}
          aria-invalid={errors?.url !== undefined}
          placeholder={t("discord.url_placeholder")}
          className={cn(
            "min-w-0 flex-1 font-mono",
            errors?.url && "border-danger"
          )}
          value={row.url}
          onChange={(change) => onEdit({ url: change.target.value })}
          {...commitOn}
        />
        <Button
          data-ui="control"
          data-discord-reveal
          size="icon-xs"
          variant="ghost"
          aria-pressed={revealed}
          aria-label={revealed ? t("discord.url_hide") : t("discord.url_show")}
          title={revealed ? t("discord.url_hide") : t("discord.url_show")}
          className="text-muted-foreground hover:text-foreground"
          onClick={() => setRevealed((shown) => !shown)}
        >
          {revealed ? (
            <EyeOffIcon className="size-3" />
          ) : (
            <EyeIcon className="size-3" />
          )}
        </Button>
      </div>
      <FieldErrors errors={errors} fields={["url"]} limits={limits} />
      <TestResult test={test} />
    </div>
  )
}

/** The errors of `fields`, in the page's words; the engine's words as the tooltip. */
function FieldErrors({
  errors,
  fields,
  limits,
}: {
  errors: RowErrors | undefined
  fields: WebhookField[]
  limits: DiscordLimits
}) {
  const { t } = useLocale()
  const shown = fields.flatMap((field) => {
    const error: FieldError | undefined = errors?.[field]
    return error ? [{ field, error }] : []
  })
  if (shown.length === 0) {
    return null
  }
  return (
    <>
      {shown.map(({ field, error }) => (
        <p
          key={field}
          data-ui="label"
          data-discord-error-for={field}
          data-discord-error-kind={error.kind}
          role="alert"
          title={error.detail || undefined}
          className="text-ui-sm break-words text-danger"
        >
          {fill(t(ERROR_TEXT[error.kind]), {
            max: String(
              error.kind === "label"
                ? limits.max_label_chars
                : limits.min_magnitude[1]
            ),
            min: String(limits.min_magnitude[0]),
          })}
        </p>
      ))}
    </>
  )
}

function TestResult({ test }: { test: TestState | null }) {
  const { t } = useLocale()
  if (!test) {
    return null
  }
  switch (test.state) {
    case "busy":
      return (
        <p
          data-discord-test-result="busy"
          className="text-ui-sm text-muted-foreground"
        >
          {t("discord.testing_hint")}
        </p>
      )
    case "ok":
      return (
        <p
          data-discord-test-result="ok"
          className="flex items-start gap-1.5 text-ui-sm text-ok"
        >
          <CheckCircle2Icon className="mt-0.5 size-3 shrink-0" />
          <span className="min-w-0">{t("discord.test_ok")}</span>
        </p>
      )
    case "error":
      return (
        <p
          data-discord-test-result="error"
          role="alert"
          className="flex items-start gap-1.5 text-ui-sm text-danger"
        >
          <XCircleIcon className="mt-0.5 size-3 shrink-0" />
          <span className="min-w-0 break-words">{test.text}</span>
        </p>
      )
  }
}

function OptionError({
  option,
  text,
}: {
  option: DiscordOption
  text: string | undefined
}) {
  if (!text) {
    return null
  }
  return (
    <p
      data-ui="label"
      data-discord-error-for={option}
      role="alert"
      className="mt-1 text-ui-sm break-words text-danger"
    >
      {text}
    </p>
  )
}

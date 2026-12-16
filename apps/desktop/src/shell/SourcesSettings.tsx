import { useRef, useState } from "react"
import {
  CheckCircle2Icon,
  CheckIcon,
  GripVerticalIcon,
  MinusIcon,
  PencilIcon,
  PlugIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
  XCircleIcon,
} from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Input } from "@/components/ui/input.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { ConfigSource } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import {
  hasDualTransports,
  normalizeSource,
  protocolLabel,
  reorderEnabledSources,
  SOURCE_PRESETS,
  SOURCE_PROTOCOLS,
  toggleSourceTransport,
  type DataSourceConfig,
  type SourceProtocol,
  type SourceTestResult,
} from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import { configActions, useConfig, useSourceRows } from "@/state/config.ts"
import { useEngine, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import {
  dropMove,
  emptyDraft,
  enabledInOrder,
  needsProbe,
  presetSource,
  probeKey,
  savedSource,
} from "./sourceDraft.ts"

function phaseDot(phase?: string): string {
  switch (phase) {
    case "connected":
      return "bg-live"
    case "connecting":
    case "reconnecting":
      return "bg-accent"
    case "error":
      return "bg-danger"
    default:
      return "bg-dim"
  }
}

/**
 * Multi-source data configuration panel inside Settings → 資料來源:
 * supports concurrent SeedLink, FDSN Web Services, Winston Wave Server,
 * and Earthworm WaveServerV sources with live status, presets, and test.
 * The engine owns the list (`ConfigView.sources`); each change here is a
 * command, and only the edit dialog and a drag in progress are local.
 */
export function SourcesSettingsSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = configActions(engine)
  const { rows } = useSourceRows()
  const sources = useConfig((view) => view.sources)
  const builtinIds = useConfig((view) => view.builtin_ids)
  const needsApply = useConfig((view) => view.needs_apply)
  const [draggingId, setDraggingId] = useState<string | null>(null)
  /** The enabled ids in the order of the drag in progress. */
  const [dragOrder, setDragOrder] = useState<string[] | null>(null)
  const rowRefs = useRef(new Map<string, HTMLDivElement>())
  const dragOrderRef = useRef(dragOrder)
  dragOrderRef.current = dragOrder
  const [editing, setEditing] = useState<DataSourceConfig | null>(null)
  const [isNew, setIsNew] = useState(false)
  const [testing, setTesting] = useState(false)
  const [saving, setSaving] = useState(false)
  const [refreshingFdsn, setRefreshingFdsn] = useState(false)
  const [testResult, setTestResult] = useState<SourceTestResult | null>(null)
  const [verifiedKey, setVerifiedKey] = useState<string | null>(null)
  const [originalKey, setOriginalKey] = useState<string | null>(null)
  const [applying, setApplying] = useState(false)

  const statusById = new Map(
    rows.flatMap((row) => (row.status ? [[row.id, row.status] as const] : []))
  )
  const isBuiltin = (src: Pick<DataSourceConfig, "id">) =>
    builtinIds.includes(src.id)

  /** Saves one source; the engine echoes the new list. */
  function save(source: ConfigSource): Promise<boolean> {
    return actions.upsertSource(source).then(
      () => true,
      (error: unknown) => {
        reportToEngine("error", `source_upsert: ${String(error)}`)
        return false
      }
    )
  }

  function remove(id: string) {
    void actions
      .removeSource(id)
      .catch((error: unknown) =>
        reportToEngine("error", `source_remove: ${String(error)}`)
      )
  }

  function apply() {
    setApplying(true)
    void actions
      .applySources()
      .catch((error: unknown) =>
        reportToEngine("error", `sources_apply: ${String(error)}`)
      )
      .finally(() => setApplying(false))
  }

  async function probeSource(
    norm: DataSourceConfig
  ): Promise<SourceTestResult> {
    setTestResult(null)
    try {
      const res = await engine.testSource(norm)
      setTestResult(res)
      setVerifiedKey(res.ok ? probeKey(norm) : null)
      return res
    } catch (err) {
      const failed: SourceTestResult = {
        ok: false,
        protocol: norm.protocol,
        endpoint: norm.endpoint,
        channels: 0,
        stations: 0,
        detail: String(err),
      }
      setTestResult(failed)
      setVerifiedKey(null)
      return failed
    }
  }

  async function saveDraft() {
    if (!editing || testing || saving) {
      return
    }
    const norm = savedSource(editing, sources)
    if (!norm) {
      return
    }
    const key = probeKey(norm)
    setSaving(true)
    if (
      needsProbe(norm, isNew, originalKey) &&
      !(testResult?.ok && verifiedKey === key)
    ) {
      const res = await probeSource(norm)
      if (!res.ok) {
        setSaving(false)
        return
      }
    }
    const saved = await save(norm)
    setSaving(false)
    if (!saved) {
      return
    }
    setEditing(null)
    setTestResult(null)
    setVerifiedKey(null)
    setOriginalKey(null)
  }

  async function runTest() {
    if (!editing || testing || saving) {
      return
    }
    const norm = normalizeSource(editing, editing.id)
    if (!norm) {
      return
    }
    setTesting(true)
    try {
      await probeSource(norm)
    } finally {
      setTesting(false)
    }
  }

  async function runRefreshFdsn() {
    if (!editing || isNew || testing || saving || refreshingFdsn) {
      return
    }
    setRefreshingFdsn(true)
    setTestResult(null)
    try {
      await actions.refreshSourceFdsn(editing.id)
      setTestResult({
        ok: true,
        protocol: editing.protocol,
        endpoint: editing.protocol === "fdsn" ? editing.endpoint : editing.fdsn,
        channels: 0,
        stations: 0,
        detail: t("sources.refresh_fdsn_done"),
      })
    } catch (err) {
      setTestResult({
        ok: false,
        protocol: editing.protocol,
        endpoint: editing.protocol === "fdsn" ? editing.endpoint : editing.fdsn,
        channels: 0,
        stations: 0,
        detail: String(err),
      })
    } finally {
      setRefreshingFdsn(false)
    }
  }

  if (editing) {
    const isFdsn = editing.protocol === "fdsn"
    const valid = editing.endpoint.trim().length > 0
    const canRefreshFdsn =
      !isNew &&
      statusById.has(editing.id) &&
      (isFdsn || (editing.fdsn.trim().length > 0 && editing.use_fdsn))
    return (
      <div data-source-editor className="flex flex-col gap-2.5">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-ui font-medium">
            {isNew ? t("sources.add_title") : t("sources.edit_title")}
          </h3>
          <Button
            data-ui="control"
            size="xs"
            variant="ghost"
            disabled={testing || saving}
            onClick={() => {
              setEditing(null)
              setTestResult(null)
              setVerifiedKey(null)
            }}
          >
            {t("confirm.cancel")}
          </Button>
        </div>

        <div className="grid grid-cols-2 gap-2">
          <label className="flex flex-col gap-1">
            <span className="text-ui-sm text-muted-foreground">
              {t("sources.name")}
            </span>
            <Input
              data-ui="control"
              data-source-name
              value={editing.name}
              placeholder={t("sources.name_placeholder")}
              className="h-[calc(var(--control-h)+6px)] text-ui"
              onChange={(e) => setEditing({ ...editing, name: e.target.value })}
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-ui-sm text-muted-foreground">
              {t("sources.protocol")}
            </span>
            <select
              data-ui="control"
              data-source-protocol
              value={editing.protocol}
              onChange={(e) => {
                const protocol = e.target.value as SourceProtocol
                setTestResult(null)
                setEditing({
                  ...editing,
                  protocol,
                  endpoint:
                    editing.endpoint === "127.0.0.1:18000" ||
                    editing.endpoint === "127.0.0.1:16022" ||
                    editing.endpoint === "https://"
                      ? protocol === "fdsn"
                        ? "https://"
                        : protocol === "seedlink"
                          ? "127.0.0.1:18000"
                          : "127.0.0.1:16022"
                      : editing.endpoint,
                })
              }}
              className={cn(
                "h-[calc(var(--control-h)+6px)] rounded-[3px] border border-input bg-panel px-2 text-ui text-foreground outline-none",
                FOCUS_RING
              )}
            >
              {SOURCE_PROTOCOLS.map((p) => (
                <option key={p} value={p}>
                  {t(`sources.proto_${p}`)}
                </option>
              ))}
            </select>
          </label>
        </div>

        <label className="flex flex-col gap-1">
          <span className="text-ui-sm text-muted-foreground">
            {isFdsn ? t("sources.endpoint_fdsn") : t("sources.endpoint_host")}
          </span>
          <Input
            data-ui="control"
            data-source-endpoint
            value={editing.endpoint}
            placeholder={
              isFdsn
                ? "https://service.earthscope.org"
                : editing.protocol === "seedlink"
                  ? "rtserve.earthscope.org:18000"
                  : "127.0.0.1:16022"
            }
            className="h-[calc(var(--control-h)+6px)] font-mono text-ui-sm"
            onChange={(e) => {
              setTestResult(null)
              setEditing({ ...editing, endpoint: e.target.value })
            }}
          />
        </label>

        {!isFdsn ? (
          <label className="flex flex-col gap-1">
            <span className="text-ui-sm text-muted-foreground">
              {t("sources.paired_fdsn")}
            </span>
            <Input
              data-ui="control"
              data-source-fdsn
              value={editing.fdsn}
              placeholder="https://service.earthscope.org"
              className="h-[calc(var(--control-h)+6px)] font-mono text-ui-sm"
              onChange={(e) => setEditing({ ...editing, fdsn: e.target.value })}
            />
          </label>
        ) : null}

        {hasDualTransports(editing) ? (
          <div className="flex flex-col gap-1.5 rounded-[3px] border border-border/70 bg-panel/60 px-2.5 py-2">
            <div className="flex flex-wrap items-center gap-2">
              <TransportToggleButton
                label="SeedLink"
                checked={editing.use_seedlink}
                tone="live"
                testAttr="data-edit-seedlink-toggle"
                onClick={() => {
                  setTestResult(null)
                  setEditing(toggleSourceTransport(editing, "seedlink"))
                }}
              />
              <TransportToggleButton
                label="FDSN"
                checked={editing.use_fdsn}
                tone="accent"
                testAttr="data-edit-fdsn-toggle"
                onClick={() => {
                  setTestResult(null)
                  setEditing(toggleSourceTransport(editing, "fdsn"))
                }}
              />
            </div>
            <span className="text-micro text-muted-foreground">
              {t("sources.transport_hint")}
            </span>
          </div>
        ) : null}

        <label className="flex flex-col gap-1">
          <span className="text-ui-sm text-muted-foreground">
            {t("sources.filter")}
          </span>
          <Input
            data-ui="control"
            data-source-filter
            value={editing.filter}
            placeholder="TW.*.*.BH?, IU.TATO.00.BH?"
            className="h-[calc(var(--control-h)+6px)] font-mono text-ui-sm"
            onChange={(e) => setEditing({ ...editing, filter: e.target.value })}
          />
          <span className="text-micro text-muted-foreground">
            {t("sources.filter_hint")}
          </span>
        </label>

        {editing.protocol !== "seedlink" ? (
          <label className="flex items-center justify-between gap-2">
            <span className="text-ui-sm text-muted-foreground">
              {t("sources.poll_secs")}
            </span>
            <Input
              data-ui="control"
              data-source-poll
              type="number"
              min={3}
              max={300}
              value={editing.poll_secs}
              className="h-[calc(var(--control-h)+6px)] w-24 text-right font-mono text-ui-sm"
              onChange={(e) =>
                setEditing({
                  ...editing,
                  poll_secs: Math.max(
                    3,
                    Math.min(300, Number(e.target.value) || 10)
                  ),
                })
              }
            />
          </label>
        ) : null}

        <div className="flex flex-col gap-1.5 rounded-[3px] border border-border/70 bg-panel/60 px-2.5 py-2">
          <label className="flex cursor-pointer items-start gap-2">
            <input
              type="checkbox"
              data-ui="control"
              data-source-enabled-toggle
              checked={editing.enabled}
              className="mt-0.5 size-3.5 shrink-0 accent-[var(--accent)]"
              onChange={(e) =>
                setEditing({ ...editing, enabled: e.target.checked })
              }
            />
            <span className="flex flex-col">
              <span className="text-ui-sm font-medium text-foreground">
                {t("sources.enabled")}
              </span>
              <span className="text-micro text-muted-foreground">
                {t("sources.enabled_hint")}
              </span>
            </span>
          </label>
          <label className="flex cursor-pointer items-start gap-2">
            <input
              type="checkbox"
              data-ui="control"
              data-source-auto-connect-toggle
              checked={editing.auto_connect}
              className="mt-0.5 size-3.5 shrink-0 accent-[var(--accent)]"
              onChange={(e) =>
                setEditing({ ...editing, auto_connect: e.target.checked })
              }
            />
            <span className="flex flex-col">
              <span className="text-ui-sm font-medium text-foreground">
                {t("sources.auto_connect")}
              </span>
              <span className="text-micro text-muted-foreground">
                {t("sources.auto_connect_hint")}
              </span>
            </span>
          </label>
        </div>

        {testResult ? (
          <div
            data-source-test-result
            className={cn(
              "flex items-start gap-1.5 rounded-[3px] border px-2 py-1.5 text-ui-sm",
              testResult.ok
                ? "border-ok/40 bg-ok/10 text-ok"
                : "border-danger/40 bg-danger/10 text-danger"
            )}
          >
            {testResult.ok ? (
              <CheckCircle2Icon className="mt-0.5 size-3.5 shrink-0" />
            ) : (
              <XCircleIcon className="mt-0.5 size-3.5 shrink-0" />
            )}
            <span className="min-w-0 flex-1 font-mono break-words">
              {testResult.detail}
            </span>
          </div>
        ) : null}

        <div className="mt-1 flex items-center justify-between gap-2 border-t pt-2">
          <div className="flex items-center gap-1.5">
            <Button
              data-ui="control"
              data-source-test
              size="xs"
              variant="outline"
              disabled={!valid || testing || saving || refreshingFdsn}
              className="gap-1"
              onClick={() => {
                void runTest()
              }}
            >
              {testing ? (
                <Spinner className="size-3" />
              ) : (
                <PlugIcon className="size-3" />
              )}
              {testing ? t("sources.testing") : t("sources.test")}
            </Button>
            {canRefreshFdsn ? (
              <Button
                data-ui="control"
                data-source-refresh-fdsn
                size="xs"
                variant="outline"
                disabled={testing || saving || refreshingFdsn}
                className="gap-1"
                onClick={() => {
                  void runRefreshFdsn()
                }}
              >
                {refreshingFdsn ? (
                  <Spinner className="size-3" />
                ) : (
                  <RefreshCwIcon className="size-3" />
                )}
                {refreshingFdsn
                  ? t("sources.refreshing_fdsn")
                  : t("sources.refresh_fdsn")}
              </Button>
            ) : null}
          </div>
          <Button
            data-ui="control"
            data-source-save
            size="xs"
            variant="default"
            disabled={!valid || testing || saving || refreshingFdsn}
            className="gap-1"
            onClick={() => {
              void saveDraft()
            }}
          >
            {saving ? <Spinner className="size-3" /> : null}
            {saving ? t("sources.testing") : t("sources.save_item")}
          </Button>
        </div>
      </div>
    )
  }

  const enabledSources = enabledInOrder(sources, dragOrder)
  const disabledSources = sources.filter((src) => !src.enabled)

  function handleDragMove(dragId: string, clientY: number) {
    const curEnabled = enabledInOrder(sources, dragOrderRef.current)
    const fromIdx = curEnabled.findIndex((s) => s.id === dragId)
    if (fromIdx < 0) {
      return
    }
    for (let i = 0; i < curEnabled.length; i += 1) {
      const target = curEnabled[i]!
      if (target.id === dragId) {
        continue
      }
      const el = rowRefs.current.get(target.id)
      if (!el) {
        continue
      }
      const rect = el.getBoundingClientRect()
      const midY = rect.top + rect.height / 2
      if ((fromIdx < i && clientY > midY) || (fromIdx > i && clientY < midY)) {
        const next = reorderEnabledSources(curEnabled, dragId, target.id).map(
          (s) => s.id
        )
        dragOrderRef.current = next
        setDragOrder(next)
        break
      }
    }
  }

  /** Ends a drag: the new order becomes one `source_move`. */
  function finishDrag(dragId: string) {
    const order = dragOrderRef.current
    setDraggingId(null)
    const move = order ? dropMove(sources, order, dragId) : null
    if (!move) {
      setDragOrder(null)
      return
    }
    void actions
      .moveSource(move.id, move.before)
      .catch((error: unknown) =>
        reportToEngine("error", `source_move: ${String(error)}`)
      )
      .finally(() => setDragOrder(null))
  }

  function renderEnabledRow(src: ConfigSource, rank: number) {
    const live = statusById.get(src.id)
    const dual = hasDualTransports(src)
    const isDragging = draggingId === src.id
    return (
      <div
        key={src.id}
        ref={(el) => {
          if (el) {
            rowRefs.current.set(src.id, el)
          } else {
            rowRefs.current.delete(src.id)
          }
        }}
        data-source-row={src.id}
        data-source-enabled="true"
        className={cn(
          "flex items-center gap-1.5 rounded-[3px] border bg-raised/45 px-2 py-1.5 transition-colors",
          isDragging && "border-accent/80 bg-raised/90 shadow-sm"
        )}
      >
        {enabledSources.length > 1 ? (
          <button
            type="button"
            // Pointer only (drag to reorder, no keyboard action): no Tab stop.
            tabIndex={-1}
            data-ui="control"
            data-source-drag={src.id}
            aria-label={t("sources.drag_handle")}
            title={t("sources.drag_priority_hint")}
            className="flex shrink-0 cursor-grab items-center gap-0.5 rounded-[2px] px-0.5 py-1 text-muted-foreground hover:text-foreground active:cursor-grabbing"
            onPointerDown={(e) => {
              e.preventDefault()
              e.currentTarget.setPointerCapture(e.pointerId)
              setDraggingId(src.id)
            }}
            onPointerMove={(e) => {
              if (draggingId !== src.id) {
                return
              }
              handleDragMove(src.id, e.clientY)
            }}
            onPointerUp={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                e.currentTarget.releasePointerCapture(e.pointerId)
              }
              finishDrag(src.id)
            }}
            onPointerCancel={() => {
              setDraggingId(null)
              setDragOrder(null)
            }}
          >
            <GripVerticalIcon className="size-3.5" />
            <span className="font-mono text-micro tabular-nums">
              {rank + 1}
            </span>
          </button>
        ) : null}

        <Button
          data-ui="control"
          data-source-toggle={src.id}
          size="icon-xs"
          variant="outline"
          aria-label={t("sources.disable")}
          title={t("sources.disable")}
          className="size-[calc(var(--control-h)-2px)] shrink-0 text-muted-foreground hover:border-accent/50 hover:text-accent"
          onClick={() => void save({ ...src, enabled: false })}
        >
          <MinusIcon className="size-3" />
        </Button>

        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span
              className={cn(
                "size-1.5 shrink-0 rounded-full",
                phaseDot(live?.phase)
              )}
              title={live?.detail || live?.phase || ""}
            />
            <span className="truncate font-medium">{src.name}</span>
            {!dual ? (
              <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 font-mono text-micro text-muted-foreground">
                {protocolLabel(src.protocol)}
              </span>
            ) : null}
            {isBuiltin(src) ? (
              <span
                data-source-builtin={src.id}
                className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/70 bg-panel px-1 text-micro text-muted-foreground"
              >
                {t("sources.builtin")}
              </span>
            ) : null}
            {live && live.channels > 0
              ? (() => {
                  const subStations = new Set(
                    (live.streams ?? []).map((s) => {
                      const [net = "", sta = ""] = s.split(".")
                      return `${net}.${sta}`
                    })
                  ).size
                  const avail = live.available_stations ?? 0
                  const label =
                    subStations > 0 && avail > subStations
                      ? fill(t("sources.subscribed_of_total"), {
                          stations: String(subStations),
                          total: String(avail),
                          channels: String(live.channels),
                        })
                      : subStations > 0
                        ? fill(t("sources.subscribed_summary"), {
                            stations: String(subStations),
                            channels: String(live.channels),
                          })
                        : fill(t("sources.channel_count"), {
                            n: String(live.channels),
                          })
                  return (
                    <span className="ml-auto shrink-0 font-mono text-micro text-muted-foreground">
                      {label}
                    </span>
                  )
                })()
              : null}
          </div>
          <p className="mt-0.5 truncate font-mono text-micro text-muted-foreground">
            {src.use_seedlink || src.protocol !== "seedlink"
              ? src.endpoint
              : src.fdsn}
            {src.filter ? ` · ${src.filter}` : ""}
          </p>
          {dual ? (
            <div
              className="mt-1.5 flex flex-wrap items-center gap-1.5"
              title={t("sources.transport_hint")}
            >
              <TransportToggleButton
                label="SeedLink"
                checked={src.use_seedlink}
                tone="live"
                dataSourceId={src.id}
                dataAttrName="seedlink"
                onClick={() =>
                  void save(toggleSourceTransport(src, "seedlink"))
                }
              />
              <TransportToggleButton
                label="FDSN"
                checked={src.use_fdsn}
                tone="accent"
                dataSourceId={src.id}
                dataAttrName="fdsn"
                onClick={() => void save(toggleSourceTransport(src, "fdsn"))}
              />
            </div>
          ) : null}
          {live?.phase === "error" && live.detail ? (
            <p
              title={live.detail}
              className="mt-0.5 truncate text-micro text-danger"
            >
              {live.detail}
            </p>
          ) : null}
        </div>

        <button
          type="button"
          tabIndex={0}
          role="switch"
          aria-checked={src.auto_connect}
          data-ui="control"
          data-source-auto-toggle={src.id}
          title={t("sources.auto_connect_hint")}
          onClick={() => void save({ ...src, auto_connect: !src.auto_connect })}
          className="flex shrink-0 cursor-pointer items-center gap-1.5 rounded-[3px] px-1.5 py-0.5 text-micro text-muted-foreground transition-colors hover:bg-panel/80 hover:text-foreground"
        >
          <span>{t("sources.auto_connect")}</span>
          <span
            aria-hidden="true"
            className={cn(
              "relative inline-flex h-3.5 w-6 shrink-0 items-center rounded-full border transition-colors",
              src.auto_connect
                ? "border-accent/60 bg-accent/80"
                : "border-border bg-panel"
            )}
          >
            <span
              className={cn(
                "block size-2.5 rounded-full bg-background transition-transform",
                src.auto_connect ? "translate-x-2.5" : "translate-x-0.5"
              )}
            />
          </span>
        </button>

        <div className="flex shrink-0 items-center gap-0.5">
          <Button
            data-ui="control"
            data-source-edit={src.id}
            size="icon-xs"
            variant="ghost"
            aria-label={t("sources.edit_title")}
            onClick={() => {
              setIsNew(false)
              setEditing({ ...src })
              setOriginalKey(probeKey(src))
              setTestResult(null)
              setVerifiedKey(null)
            }}
          >
            <PencilIcon className="size-3" />
          </Button>
          {!isBuiltin(src) ? (
            <Button
              data-ui="control"
              data-source-delete={src.id}
              size="icon-xs"
              variant="ghost"
              aria-label={t("sources.delete")}
              className="text-muted-foreground hover:text-danger"
              onClick={() => remove(src.id)}
            >
              <Trash2Icon className="size-3" />
            </Button>
          ) : null}
        </div>
      </div>
    )
  }

  function renderDisabledRow(src: ConfigSource) {
    return (
      <div
        key={src.id}
        data-source-row={src.id}
        data-source-enabled="false"
        className="group flex items-center gap-2 rounded-[3px] border border-border/35 bg-panel/25 px-2 py-1.5"
      >
        <Button
          data-ui="control"
          data-source-toggle={src.id}
          size="icon-xs"
          variant="outline"
          aria-label={t("sources.enable")}
          title={t("sources.enable")}
          className="size-[calc(var(--control-h)-2px)] shrink-0 border-live/60 bg-live/15 text-live hover:border-live hover:bg-live/25 hover:text-live"
          onClick={() => void save({ ...src, enabled: true })}
        >
          <PlusIcon className="size-3" />
        </Button>

        <div className="min-w-0 flex-1 opacity-40 transition-opacity group-hover:opacity-70">
          <div className="flex items-center gap-1.5">
            <span className="truncate text-ui-sm font-medium">{src.name}</span>
            <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/60 px-1 font-mono text-micro text-muted-foreground">
              {protocolLabel(src.protocol)}
            </span>
            {isBuiltin(src) ? (
              <span
                data-source-builtin={src.id}
                className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/50 px-1 text-micro text-muted-foreground"
              >
                {t("sources.builtin")}
              </span>
            ) : null}
          </div>
          <p className="mt-0.5 truncate font-mono text-micro text-muted-foreground">
            {src.endpoint}
            {src.filter ? ` · ${src.filter}` : ""}
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-0.5 opacity-35 transition-opacity group-hover:opacity-75">
          <Button
            data-ui="control"
            data-source-edit={src.id}
            size="icon-xs"
            variant="ghost"
            aria-label={t("sources.edit_title")}
            onClick={() => {
              setIsNew(false)
              setEditing({ ...src })
              setOriginalKey(probeKey(src))
              setTestResult(null)
              setVerifiedKey(null)
            }}
          >
            <PencilIcon className="size-3" />
          </Button>
          {!isBuiltin(src) ? (
            <Button
              data-ui="control"
              data-source-delete={src.id}
              size="icon-xs"
              variant="ghost"
              aria-label={t("sources.delete")}
              className="text-muted-foreground hover:text-danger"
              onClick={() => remove(src.id)}
            >
              <Trash2Icon className="size-3" />
            </Button>
          ) : null}
        </div>
      </div>
    )
  }

  return (
    <div data-sources-settings className="flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-ui-sm text-muted-foreground">{t("sources.intro")}</p>
        <Button
          data-ui="control"
          data-source-add
          size="xs"
          variant="outline"
          className="shrink-0 gap-1"
          onClick={() => {
            setIsNew(true)
            setEditing(emptyDraft("seedlink"))
            setOriginalKey(null)
            setTestResult(null)
            setVerifiedKey(null)
          }}
        >
          <PlusIcon className="size-3" />
          {t("sources.add")}
        </Button>
      </div>

      <div className="flex flex-col gap-1.5" data-sources-enabled-section>
        <div className="flex items-center justify-between gap-2 px-0.5 text-ui-sm font-medium text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <span>{t("sources.section_enabled")}</span>
            {enabledSources.length > 1 ? (
              <span className="text-micro font-normal text-muted-foreground">
                · {t("sources.drag_priority_hint")}
              </span>
            ) : null}
          </span>
          <span className="font-mono text-micro">{enabledSources.length}</span>
        </div>
        {enabledSources.length > 0 ? (
          enabledSources.map((src, idx) => renderEnabledRow(src, idx))
        ) : (
          <p className="rounded-[3px] border border-dashed py-2.5 text-center text-ui-sm text-muted-foreground">
            {t("sources.none_enabled")}
          </p>
        )}
      </div>

      {disabledSources.length > 0 ? (
        <div className="flex flex-col gap-1" data-sources-disabled-section>
          <div className="flex items-center justify-between px-0.5 text-micro font-medium text-muted-foreground">
            <span>{t("sources.section_disabled")}</span>
            <span className="font-mono">{disabledSources.length}</span>
          </div>
          {disabledSources.map(renderDisabledRow)}
        </div>
      ) : null}

      <div>
        <SectionLabel className="mb-1">{t("sources.presets")}</SectionLabel>
        <div className="flex flex-wrap gap-1">
          {SOURCE_PRESETS.map((preset) => (
            <Button
              key={`${preset.protocol}-${preset.name}`}
              data-ui="control"
              data-source-preset={preset.name}
              size="xs"
              variant="outline"
              className="h-[calc(var(--control-h)+2px)] gap-1 px-1.5 text-ui-sm"
              onClick={() => void save(presetSource(preset))}
            >
              <PlusIcon className="size-2.5" />
              <span>{preset.name}</span>
            </Button>
          ))}
        </div>
      </div>

      <div className="mt-1 flex items-center justify-between gap-2 border-t pt-2">
        <span className="text-ui-sm text-muted-foreground">
          {fill(t("sources.enabled_count"), {
            n: String(sources.filter((s) => s.enabled).length),
          })}
        </span>
        <Button
          data-ui="control"
          data-sources-apply
          data-needs-apply={needsApply}
          size="xs"
          variant={needsApply ? "default" : "outline"}
          disabled={applying}
          className="gap-1"
          onClick={apply}
        >
          {applying ? (
            <Spinner className="size-3" />
          ) : (
            <RefreshCwIcon className="size-3" />
          )}
          {t("sources.apply")}
        </Button>
      </div>
    </div>
  )
}

function TransportToggleButton({
  label,
  checked,
  tone,
  dataSourceId,
  dataAttrName,
  testAttr,
  onClick,
}: {
  label: string
  checked: boolean
  tone: "live" | "accent"
  dataSourceId?: string
  dataAttrName?: "seedlink" | "fdsn"
  testAttr?: string
  onClick: () => void
}) {
  const extraProps: Record<string, string | boolean> = {}
  if (dataSourceId && dataAttrName === "seedlink") {
    extraProps["data-source-seedlink-toggle"] = dataSourceId
  } else if (dataSourceId && dataAttrName === "fdsn") {
    extraProps["data-source-fdsn-toggle"] = dataSourceId
  }
  if (testAttr) {
    extraProps[testAttr] = true
  }
  return (
    <button
      type="button"
      tabIndex={0}
      role="checkbox"
      aria-checked={checked}
      data-ui="control"
      {...extraProps}
      onClick={onClick}
      className={cn(
        "inline-flex cursor-pointer items-center gap-1.5 rounded-[3px] border px-2 py-0.5 font-mono text-micro leading-none transition-colors active:scale-[0.98]",
        checked
          ? tone === "live"
            ? "border-live/50 bg-live/12 text-foreground hover:border-live/80 hover:bg-live/20"
            : "border-accent/50 bg-accent/12 text-foreground hover:border-accent/80 hover:bg-accent/20"
          : "border-border bg-panel text-muted-foreground hover:border-foreground/40 hover:bg-raised hover:text-foreground"
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          "flex size-3 shrink-0 items-center justify-center rounded-[2px] border transition-colors",
          checked
            ? tone === "live"
              ? "border-live bg-live text-background"
              : "border-accent bg-accent text-accent-foreground"
            : "border-muted-foreground/60 bg-background/60"
        )}
      >
        {checked ? <CheckIcon className="size-2.5 stroke-[3]" /> : null}
      </span>
      <span className={cn(!checked && "line-through opacity-75")}>{label}</span>
    </button>
  )
}

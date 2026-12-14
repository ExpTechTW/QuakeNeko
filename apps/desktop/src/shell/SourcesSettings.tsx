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
import { Input } from "@/components/ui/input.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import {
  activeSourcesSignature,
  defaultSources,
  hasDualTransports,
  isBuiltinSource,
  normalizeSource,
  protocolLabel,
  readSources,
  reorderEnabledSources,
  SOURCE_PRESETS,
  SOURCE_PROTOCOLS,
  toggleSourceTransport,
  writeSources,
  type DataSourceConfig,
  type SourceProtocol,
  type SourceTestResult,
} from "@/engine/sources.ts"
import { fill } from "@/i18n/index.ts"
import {
  useEngine,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import { cn } from "cn"

let draftSeq = 1
function nextId(prefix: string): string {
  draftSeq += 1
  return `src-${prefix}-${Math.round(performance.now()).toString(36)}-${draftSeq}`
}

function emptyDraft(protocol: SourceProtocol = "seedlink"): DataSourceConfig {
  return {
    id: nextId("custom"),
    name: "",
    protocol,
    enabled: true,
    auto_connect: true,
    endpoint:
      protocol === "fdsn"
        ? "https://"
        : protocol === "seedlink"
          ? "127.0.0.1:18000"
          : "127.0.0.1:16022",
    fdsn: "",
    discover_taiwan: false,
    filter: "",
    poll_secs: protocol === "fdsn" ? 15 : 10,
    use_seedlink: protocol === "seedlink",
    use_fdsn: protocol === "fdsn",
  }
}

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
 */
export function SourcesSettingsSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const liveStatuses = useSessionSelector((state) => state.sources)
  const [sources, setSources] = useState<DataSourceConfig[]>(() =>
    readSources()
  )
  const [appliedSig, setAppliedSig] = useState<string>(() =>
    activeSourcesSignature(sources)
  )
  const [draggingId, setDraggingId] = useState<string | null>(null)
  const rowRefs = useRef(new Map<string, HTMLDivElement>())
  const sourcesRef = useRef(sources)
  sourcesRef.current = sources
  const [editing, setEditing] = useState<DataSourceConfig | null>(null)
  const [isNew, setIsNew] = useState(false)
  const [testing, setTesting] = useState(false)
  const [saving, setSaving] = useState(false)
  const [refreshingFdsn, setRefreshingFdsn] = useState(false)
  const [testResult, setTestResult] = useState<SourceTestResult | null>(null)
  const [verifiedKey, setVerifiedKey] = useState<string | null>(null)
  const [originalKey, setOriginalKey] = useState<string | null>(null)
  const [applying, setApplying] = useState(false)

  const dirty = activeSourcesSignature(sources) !== appliedSig

  function probeKey(src: DataSourceConfig): string {
    return [
      src.protocol,
      src.endpoint,
      src.fdsn,
      src.filter,
      src.discover_taiwan ? "1" : "0",
      src.use_seedlink ? "1" : "0",
      src.use_fdsn ? "1" : "0",
    ].join("|")
  }

  const statusById = new Map(liveStatuses.map((s) => [s.id, s]))

  function updateList(next: DataSourceConfig[]) {
    writeSources(next)
    setSources(next)
  }

  function applyAndConnect(list: DataSourceConfig[]) {
    writeSources(list)
    setAppliedSig(activeSourcesSignature(list))
    setApplying(true)
    const enabled = list.filter((s) => s.enabled)
    const req =
      enabled.length === 0
        ? engine.disconnect()
        : engine.connectSources(list, true)
    void req
      .catch(() => undefined)
      .finally(() => setApplying(false))
  }

  function addPreset(preset: (typeof SOURCE_PRESETS)[number]) {
    const slug = preset.name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "")
    const id = nextId(slug || "preset")
    const item: DataSourceConfig = {
      ...preset,
      id,
      enabled: true,
      auto_connect: true,
      use_seedlink: preset.protocol === "seedlink",
      use_fdsn: preset.protocol === "fdsn" || preset.fdsn.trim() !== "",
    }
    const next = [...sources, item]
    updateList(next)
  }

  async function probeSource(norm: DataSourceConfig): Promise<SourceTestResult> {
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
    const norm = normalizeSource(editing, editing.id)
    if (!norm) {
      return
    }
    const key = probeKey(norm)
    const paramsChanged = isNew || originalKey !== key
    const needsProbe = paramsChanged || norm.enabled
    if (needsProbe && !(testResult?.ok && verifiedKey === key)) {
      setSaving(true)
      const res = await probeSource(norm)
      setSaving(false)
      if (!res.ok) {
        return
      }
    }
    const next = isNew
      ? [...sources, norm]
      : sources.map((s) => (s.id === norm.id ? norm : s))
    updateList(next)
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
      await engine.refreshSourceFdsn(editing.id)
      setTestResult({
        ok: true,
        protocol: editing.protocol,
        endpoint:
          editing.protocol === "fdsn" ? editing.endpoint : editing.fdsn,
        channels: 0,
        stations: 0,
        detail: t("sources.refresh_fdsn_done"),
      })
    } catch (err) {
      setTestResult({
        ok: false,
        protocol: editing.protocol,
        endpoint:
          editing.protocol === "fdsn" ? editing.endpoint : editing.fdsn,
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
          <h3 className="text-[12px] font-medium">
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
            <span className="text-[11px] text-muted-foreground">
              {t("sources.name")}
            </span>
            <Input
              data-ui="control"
              data-source-name
              value={editing.name}
              placeholder="GEOFON / Local SeedLink"
              className="h-7 text-[12px]"
              onChange={(e) =>
                setEditing({ ...editing, name: e.target.value })
              }
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-muted-foreground">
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
              className="h-7 rounded-[3px] border border-input bg-panel px-2 text-[12px] text-foreground outline-none focus-visible:border-accent"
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
          <span className="text-[11px] text-muted-foreground">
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
            className="h-7 font-mono text-[11px]"
            onChange={(e) => {
              setTestResult(null)
              setEditing({ ...editing, endpoint: e.target.value })
            }}
          />
        </label>

        {!isFdsn ? (
          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-muted-foreground">
              {t("sources.paired_fdsn")}
            </span>
            <Input
              data-ui="control"
              data-source-fdsn
              value={editing.fdsn}
              placeholder="https://service.earthscope.org"
              className="h-7 font-mono text-[11px]"
              onChange={(e) =>
                setEditing({ ...editing, fdsn: e.target.value })
              }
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
            <span className="text-[10px] text-dim">
              {t("sources.transport_hint")}
            </span>
          </div>
        ) : null}

        <label className="flex flex-col gap-1">
          <span className="text-[11px] text-muted-foreground">
            {t("sources.filter")}
          </span>
          <Input
            data-ui="control"
            data-source-filter
            value={editing.filter}
            placeholder="TW.*.*.BH?, IU.TATO.00.BH?"
            className="h-7 font-mono text-[11px]"
            onChange={(e) =>
              setEditing({ ...editing, filter: e.target.value })
            }
          />
          <span className="text-[10px] text-dim">{t("sources.filter_hint")}</span>
        </label>

        {editing.protocol !== "seedlink" ? (
          <label className="flex items-center justify-between gap-2">
            <span className="text-[11px] text-muted-foreground">
              {t("sources.poll_secs")}
            </span>
            <Input
              data-ui="control"
              data-source-poll
              type="number"
              min={3}
              max={300}
              value={editing.poll_secs}
              className="h-7 w-24 text-right font-mono text-[11px]"
              onChange={(e) =>
                setEditing({
                  ...editing,
                  poll_secs: Math.max(3, Math.min(300, Number(e.target.value) || 10)),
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
              <span className="text-[11px] font-medium text-foreground">
                {t("sources.enabled")}
              </span>
              <span className="text-[10px] text-muted-foreground">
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
              <span className="text-[11px] font-medium text-foreground">
                {t("sources.auto_connect")}
              </span>
              <span className="text-[10px] text-muted-foreground">
                {t("sources.auto_connect_hint")}
              </span>
            </span>
          </label>
        </div>

        {testResult ? (
          <div
            data-source-test-result
            className={cn(
              "flex items-start gap-1.5 rounded-[3px] border px-2 py-1.5 text-[11px]",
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
            <span className="min-w-0 flex-1 break-words font-mono">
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

  const enabledSources = sources.filter((src) => src.enabled)
  const disabledSources = sources.filter((src) => !src.enabled)

  function handleDragMove(dragId: string, clientY: number) {
    const curEnabled = sourcesRef.current.filter((s) => s.enabled)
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
      if (
        (fromIdx < i && clientY > midY) ||
        (fromIdx > i && clientY < midY)
      ) {
        const next = reorderEnabledSources(sourcesRef.current, dragId, target.id)
        sourcesRef.current = next
        updateList(next)
        break
      }
    }
  }

  function renderEnabledRow(src: DataSourceConfig, rank: number) {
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
            data-ui="control"
            data-source-drag={src.id}
            aria-label={t("sources.drag_handle")}
            title={t("sources.drag_priority_hint")}
            className="flex shrink-0 cursor-grab items-center gap-0.5 rounded-[2px] px-0.5 py-1 text-dim hover:text-foreground active:cursor-grabbing"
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
              setDraggingId(null)
            }}
            onPointerCancel={() => setDraggingId(null)}
          >
            <GripVerticalIcon className="size-3.5" />
            <span className="font-mono text-[9px] tabular-nums">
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
          className="size-5 shrink-0 text-muted-foreground hover:border-accent/50 hover:text-accent"
          onClick={() => {
            const next = sources.map((s) =>
              s.id === src.id ? { ...s, enabled: false } : s
            )
            updateList(next)
          }}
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
              <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 font-mono text-[10px] text-muted-foreground">
                {protocolLabel(src.protocol)}
              </span>
            ) : null}
            {isBuiltinSource(src) ? (
              <span
                data-source-builtin={src.id}
                className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/70 bg-panel px-1 text-[10px] text-muted-foreground"
              >
                {t("sources.builtin")}
              </span>
            ) : null}
            {live && live.channels > 0 ? (() => {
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
                <span className="ml-auto shrink-0 font-mono text-[10px] text-muted-foreground">
                  {label}
                </span>
              )
            })() : null}
          </div>
          <p className="mt-0.5 truncate font-mono text-[10px] text-muted-foreground">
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
                onClick={() => {
                  const next = sources.map((s) =>
                    s.id === src.id ? toggleSourceTransport(s, "seedlink") : s
                  )
                  updateList(next)
                }}
              />
              <TransportToggleButton
                label="FDSN"
                checked={src.use_fdsn}
                tone="accent"
                dataSourceId={src.id}
                dataAttrName="fdsn"
                onClick={() => {
                  const next = sources.map((s) =>
                    s.id === src.id ? toggleSourceTransport(s, "fdsn") : s
                  )
                  updateList(next)
                }}
              />
            </div>
          ) : null}
          {live?.phase === "error" && live.detail ? (
            <p
              title={live.detail}
              className="mt-0.5 truncate text-[10px] text-danger"
            >
              {live.detail}
            </p>
          ) : null}
        </div>

        <button
          type="button"
          role="switch"
          aria-checked={src.auto_connect}
          data-ui="control"
          data-source-auto-toggle={src.id}
          title={t("sources.auto_connect_hint")}
          onClick={() => {
            const next = sources.map((s) =>
              s.id === src.id ? { ...s, auto_connect: !s.auto_connect } : s
            )
            updateList(next)
          }}
          className="flex shrink-0 cursor-pointer items-center gap-1.5 rounded-[3px] px-1.5 py-0.5 text-[10px] text-muted-foreground transition-colors hover:bg-panel/80 hover:text-foreground"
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
          {!isBuiltinSource(src) ? (
            <Button
              data-ui="control"
              data-source-delete={src.id}
              size="icon-xs"
              variant="ghost"
              aria-label={t("sources.delete")}
              className="text-muted-foreground hover:text-danger"
              onClick={() => {
                if (isBuiltinSource(src)) {
                  return
                }
                const next = sources.filter((s) => s.id !== src.id)
                updateList(next.length > 0 ? next : defaultSources())
              }}
            >
              <Trash2Icon className="size-3" />
            </Button>
          ) : null}
        </div>
      </div>
    )
  }

  function renderDisabledRow(src: DataSourceConfig) {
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
          className="size-5 shrink-0 border-live/60 bg-live/15 text-live hover:border-live hover:bg-live/25 hover:text-live"
          onClick={() => {
            const next = sources.map((s) =>
              s.id === src.id ? { ...s, enabled: true } : s
            )
            updateList(next)
          }}
        >
          <PlusIcon className="size-3" />
        </Button>

        <div className="min-w-0 flex-1 opacity-40 transition-opacity group-hover:opacity-70">
          <div className="flex items-center gap-1.5">
            <span className="truncate text-[11px] font-medium">{src.name}</span>
            <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/60 px-1 font-mono text-[10px] text-muted-foreground">
              {protocolLabel(src.protocol)}
            </span>
            {isBuiltinSource(src) ? (
              <span
                data-source-builtin={src.id}
                className="inline-flex h-4 shrink-0 items-center rounded-[2px] border border-border/50 px-1 text-[10px] text-muted-foreground"
              >
                {t("sources.builtin")}
              </span>
            ) : null}
          </div>
          <p className="mt-0.5 truncate font-mono text-[10px] text-muted-foreground">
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
          {!isBuiltinSource(src) ? (
            <Button
              data-ui="control"
              data-source-delete={src.id}
              size="icon-xs"
              variant="ghost"
              aria-label={t("sources.delete")}
              className="text-muted-foreground hover:text-danger"
              onClick={() => {
                if (isBuiltinSource(src)) {
                  return
                }
                const next = sources.filter((s) => s.id !== src.id)
                updateList(next.length > 0 ? next : defaultSources())
              }}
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
        <p className="text-[11px] text-muted-foreground">
          {t("sources.intro")}
        </p>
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
        <div className="flex items-center justify-between gap-2 px-0.5 text-[11px] font-medium text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <span>{t("sources.section_enabled")}</span>
            {enabledSources.length > 1 ? (
              <span className="text-[10px] font-normal text-dim">
                · {t("sources.drag_priority_hint")}
              </span>
            ) : null}
          </span>
          <span className="font-mono text-[10px]">{enabledSources.length}</span>
        </div>
        {enabledSources.length > 0 ? (
          enabledSources.map((src, idx) => renderEnabledRow(src, idx))
        ) : (
          <p className="rounded-[3px] border border-dashed py-2.5 text-center text-[11px] text-muted-foreground">
            {t("sources.none_enabled")}
          </p>
        )}
      </div>

      {disabledSources.length > 0 ? (
        <div className="flex flex-col gap-1" data-sources-disabled-section>
          <div className="flex items-center justify-between px-0.5 text-[10px] font-medium text-dim">
            <span>{t("sources.section_disabled")}</span>
            <span className="font-mono">{disabledSources.length}</span>
          </div>
          {disabledSources.map(renderDisabledRow)}
        </div>
      ) : null}

      <div>
        <p className="mb-1 text-[11px] font-medium text-muted-foreground">
          {t("sources.presets")}
        </p>
        <div className="flex flex-wrap gap-1">
          {SOURCE_PRESETS.map((preset) => (
            <Button
              key={`${preset.protocol}-${preset.name}`}
              data-ui="control"
              data-source-preset={preset.name}
              size="xs"
              variant="outline"
              className="h-6 gap-1 px-1.5 text-[11px]"
              onClick={() => addPreset(preset)}
            >
              <PlusIcon className="size-2.5" />
              <span>{preset.name}</span>
            </Button>
          ))}
        </div>
      </div>

      <div className="mt-1 flex items-center justify-between gap-2 border-t pt-2">
        <span className="text-[11px] text-muted-foreground">
          {fill(t("sources.enabled_count"), {
            n: String(sources.filter((s) => s.enabled).length),
          })}
        </span>
        <Button
          data-ui="control"
          data-sources-apply
          size="xs"
          variant={dirty ? "default" : "outline"}
          disabled={applying}
          className="gap-1"
          onClick={() => applyAndConnect(sources)}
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
      role="checkbox"
      aria-checked={checked}
      data-ui="control"
      {...extraProps}
      onClick={onClick}
      className={cn(
        "inline-flex cursor-pointer items-center gap-1.5 rounded-[3px] border px-2 py-0.5 font-mono text-[10px] leading-none transition-colors active:scale-[0.98]",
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

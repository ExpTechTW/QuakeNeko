import { useState } from "react"
import {
  CheckCircle2Icon,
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
  DEFAULT_TAIWAN_SOURCE,
  normalizeSource,
  protocolLabel,
  readSources,
  SOURCE_PRESETS,
  SOURCE_PROTOCOLS,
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
  const [editing, setEditing] = useState<DataSourceConfig | null>(null)
  const [isNew, setIsNew] = useState(false)
  const [testing, setTesting] = useState(false)
  const [testResult, setTestResult] = useState<SourceTestResult | null>(null)
  const [applying, setApplying] = useState(false)
  const [dirty, setDirty] = useState(false)

  const statusById = new Map(liveStatuses.map((s) => [s.id, s]))

  function updateList(next: DataSourceConfig[]) {
    setSources(next)
    setDirty(true)
  }

  function applyAndConnect(list: DataSourceConfig[]) {
    writeSources(list)
    setDirty(false)
    setApplying(true)
    const enabled = list.filter((s) => s.enabled)
    const req =
      enabled.length === 0
        ? engine.disconnect()
        : engine.connectSources(list)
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
    }
    const next = [...sources, item]
    updateList(next)
  }

  function saveDraft() {
    if (!editing) {
      return
    }
    const norm = normalizeSource(editing, editing.id)
    if (!norm) {
      return
    }
    const next = isNew
      ? [...sources, norm]
      : sources.map((s) => (s.id === norm.id ? norm : s))
    updateList(next)
    setEditing(null)
    setTestResult(null)
  }

  async function runTest() {
    if (!editing) {
      return
    }
    const norm = normalizeSource(editing, editing.id)
    if (!norm) {
      return
    }
    setTesting(true)
    setTestResult(null)
    try {
      const res = await engine.testSource(norm)
      setTestResult(res)
    } catch (err) {
      setTestResult({
        ok: false,
        protocol: norm.protocol,
        endpoint: norm.endpoint,
        channels: 0,
        stations: 0,
        detail: String(err),
      })
    } finally {
      setTesting(false)
    }
  }

  if (editing) {
    const isFdsn = editing.protocol === "fdsn"
    const valid = editing.endpoint.trim().length > 0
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
            onClick={() => {
              setEditing(null)
              setTestResult(null)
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
          <Button
            data-ui="control"
            data-source-test
            size="xs"
            variant="outline"
            disabled={!valid || testing}
            className="gap-1"
            onClick={() => {
              void runTest()
            }}
          >
            {testing ? <Spinner className="size-3" /> : <PlugIcon className="size-3" />}
            {testing ? t("sources.testing") : t("sources.test")}
          </Button>
          <Button
            data-ui="control"
            data-source-save
            size="xs"
            variant="default"
            disabled={!valid}
            onClick={saveDraft}
          >
            {t("sources.save_item")}
          </Button>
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
            setTestResult(null)
          }}
        >
          <PlusIcon className="size-3" />
          {t("sources.add")}
        </Button>
      </div>

      <div className="flex flex-col gap-1.5">
        {sources.map((src) => {
          const live = statusById.get(src.id)
          return (
            <div
              key={src.id}
              data-source-row={src.id}
              className={cn(
                "flex items-start gap-2 rounded-[3px] border bg-raised/40 px-2 py-1.5",
                !src.enabled && "opacity-60"
              )}
            >
              <input
                type="checkbox"
                data-ui="control"
                data-source-toggle={src.id}
                checked={src.enabled}
                aria-label={src.name}
                className="mt-1 size-3.5 shrink-0 accent-[var(--accent)]"
                onChange={(e) => {
                  const next = sources.map((s) =>
                    s.id === src.id ? { ...s, enabled: e.target.checked } : s
                  )
                  updateList(next)
                }}
              />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-1.5">
                  <span
                    className={cn(
                      "size-1.5 shrink-0 rounded-full",
                      src.enabled ? phaseDot(live?.phase) : "bg-dim"
                    )}
                    title={live?.detail || live?.phase || ""}
                  />
                  <span className="truncate font-medium">{src.name}</span>
                  <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 font-mono text-[10px] text-muted-foreground">
                    {protocolLabel(src.protocol)}
                  </span>
                  {live && live.channels > 0 ? (
                    <span className="ml-auto shrink-0 font-mono text-[10px] text-muted-foreground">
                      {fill(t("sources.channel_count"), {
                        n: String(live.channels),
                      })}
                    </span>
                  ) : null}
                </div>
                <p className="mt-0.5 truncate font-mono text-[10px] text-muted-foreground">
                  {src.endpoint}
                  {src.filter ? ` · ${src.filter}` : ""}
                </p>
                {live?.phase === "error" && live.detail ? (
                  <p className="mt-0.5 truncate text-[10px] text-danger">
                    {live.detail}
                  </p>
                ) : null}
              </div>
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
                    setTestResult(null)
                  }}
                >
                  <PencilIcon className="size-3" />
                </Button>
                <Button
                  data-ui="control"
                  data-source-delete={src.id}
                  size="icon-xs"
                  variant="ghost"
                  aria-label={t("sources.delete")}
                  className="text-muted-foreground hover:text-danger"
                  onClick={() => {
                    const next = sources.filter((s) => s.id !== src.id)
                    updateList(
                      next.length > 0 ? next : [{ ...DEFAULT_TAIWAN_SOURCE }]
                    )
                  }}
                >
                  <Trash2Icon className="size-3" />
                </Button>
              </div>
            </div>
          )
        })}
      </div>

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

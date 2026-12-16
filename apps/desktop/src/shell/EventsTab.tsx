import { useEffect, useRef, useState, type ReactNode } from "react"
import {
  ChevronDownIcon,
  ChevronRightIcon,
  FolderOpenIcon,
  RefreshCwIcon,
  Share2Icon,
  Trash2Icon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import type { AutoEventItem, CatalogItem, SavedEvent } from "@/engine/client.ts"
import { fixed, localStamp, magnitudeText } from "@/event/format.ts"
import { eventFocusWindow, locatedEventRows } from "@/event/list.ts"
import { fill } from "@/i18n/index.ts"
import {
  depthText,
  magnitudeBadge,
  monitorActive,
  monitorStateKey,
  monitorTone,
  originStamp,
  picksText,
  placeText,
  statusChip,
} from "@/monitor/format.ts"
import { isUnread } from "@/monitor/unread.ts"
import {
  savedEventsOf,
  useActions,
  useAppMode,
  useEngine,
  useEngineNow,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { cn } from "cn"
import { TONE_CLASS } from "./MonitorControl.tsx"

/** 自動/本次偵測, 目錄 (USGS catalogue) and 已儲存 (the event folder). */
export function EventsTab() {
  const mode = useAppMode()
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {mode === "live" ? <AutoSection /> : <DetectedSection />}
      <CatalogSection />
      <SavedSection />
    </div>
  )
}

/**
 * Workspace earthquakes detected in the current History / File scan, so the
 * 定位 tab shows all multi-event detections (#1, #2, …) alongside Catalog & Saved.
 */
function DetectedSection() {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const events = useEventActions()
  const now = useEngineNow()
  const event = useSessionSelector((state) => state.event)
  const mseed = useSessionSelector((state) => state.mseed)
  const history = useSessionSelector((state) => state.history)
  const locked = event?.pending != null
  const rows = event ? locatedEventRows(event) : []

  const bounds =
    history?.state === "ready" && history.t0 !== null && history.t1 !== null
      ? { t0: history.t0, t1: history.t1 }
      : mseed && mseed.t0 !== null && mseed.t1 !== null
        ? { t0: mseed.t0, t1: mseed.t1 }
        : null

  return (
    <section data-section="detected" className="flex min-h-0 flex-[2] flex-col">
      <SectionHeader title={t("events.detected")}>
        {rows.length > 0 ? (
          <span className="ml-auto font-mono text-[11px] text-muted-foreground tabular-nums">
            {fill(t("events.multi_count"), { n: String(rows.length) })}
          </span>
        ) : null}
      </SectionHeader>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        {rows.length === 0 ? (
          <p className="flex h-full items-center justify-center px-3 text-center text-[11px] text-muted-foreground">
            {t("events.detected_none")}
          </p>
        ) : (
          rows.map((row) => {
            const stamp = localStamp(row.time, offsetSeconds)
            const coords =
              row.lat !== null && row.lon !== null
                ? `${Math.abs(row.lat).toFixed(2)}°${row.lat < 0 ? "S" : "N"} ${Math.abs(row.lon).toFixed(2)}°${row.lon < 0 ? "W" : "E"}`
                : null
            return (
              <button
                key={row.id}
                type="button"
                data-ui="control"
                data-detected={row.id}
                data-current={row.current ? "true" : "false"}
                disabled={locked}
                className={cn(
                  "relative flex w-full min-w-0 flex-col gap-0.5 border-b py-1.5 pr-2 pl-2.5 text-left hover:bg-raised disabled:opacity-50",
                  row.current && "bg-raised"
                )}
                onClick={() => {
                  if (!row.current) {
                    events.command({ type: "select_event", id: row.id })
                  }
                  const win = eventFocusWindow(row.time, bounds)
                  if (win) {
                    actions.enterEventWindow(
                      { kind: "fixed", t0: win.t0, t1: win.t1 },
                      { push: true, now: now() }
                    )
                  }
                  actions.setEventPanel({ tab: "event", collapsed: false })
                  actions.showOnMap(
                    row.lat !== null && row.lon !== null
                      ? { lat: row.lat, lon: row.lon }
                      : null
                  )
                }}
              >
                {row.current ? (
                  <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
                ) : null}
                <span className="flex min-w-0 items-center gap-1.5 font-mono text-[11px] tabular-nums">
                  <span
                    className={cn(
                      "inline-flex h-4 min-w-6 shrink-0 items-center justify-center rounded-[2px] px-1 text-[10px] font-semibold",
                      row.current
                        ? "bg-accent text-accent-foreground"
                        : "bg-raised text-muted-foreground"
                    )}
                  >
                    {row.label}
                  </span>
                  <span className="inline-flex h-4 shrink-0 items-center rounded-[2px] bg-panel px-1 font-semibold">
                    {row.magnitude}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-muted-foreground">
                    {row.time === null ? "—" : stamp.slice(5)}
                  </span>
                  <span className="shrink-0 text-muted-foreground">
                    {row.quality}
                  </span>
                </span>
                <span className="flex min-w-0 items-center justify-between gap-2 pl-7 font-mono text-[10px] text-muted-foreground tabular-nums">
                  <span className="min-w-0 truncate">
                    {coords ? `${coords} · ` : ""}
                    {row.depth}
                  </span>
                  <span className="shrink-0">
                    {row.picks}/{row.stations}
                  </span>
                </span>
              </button>
            )
          })
        )}
      </div>
    </section>
  )
}

function SectionHeader({
  title,
  open,
  onToggle,
  children,
}: {
  title: string
  open?: boolean
  onToggle?: () => void
  children?: ReactNode
}) {
  const collapsible = onToggle !== undefined
  return (
    <div
      className={cn(
        "flex h-6 shrink-0 items-center gap-1 px-2",
        open !== false && "border-b"
      )}
    >
      {collapsible ? (
        <button
          type="button"
          data-ui="control"
          aria-expanded={open}
          onClick={onToggle}
          className="-ml-1 flex shrink-0 items-center gap-0.5 rounded-[2px] px-1 py-0.5 text-[11px] font-medium text-muted-foreground hover:bg-raised hover:text-foreground"
        >
          {open ? (
            <ChevronDownIcon className="size-3 shrink-0" />
          ) : (
            <ChevronRightIcon className="size-3 shrink-0" />
          )}
          <span>{title}</span>
        </button>
      ) : (
        <SectionLabel as="h3" className="shrink-0">
          {title}
        </SectionLabel>
      )}
      {children}
    </div>
  )
}

/**
 * The auto monitor's events, newest first (docs/DESIGN.md, 事件 tab). This
 * component lives only while the tab is shown: the unread dots compare with
 * what was seen before it opened, and everything listed counts as seen.
 */
function AutoSection() {
  const { t } = useLocale()
  const engine = useEngine()
  const opened = useSessionSelector((state) => state.event?.auto_id ?? null)
  const items = useSessionSelector((state) => state.autoEvents)
  const monitor = useSessionSelector((state) => state.monitor)
  const events = useEventActions()
  const actions = useActions()
  const store = useWorkspaceStore()
  const [baseline] = useState(() => store.getState().autoSeen)
  const state = monitor?.state ?? null
  const stateKey = monitorStateKey(state)

  useEffect(() => {
    actions.markAutoSeen(items)
  }, [actions, items])

  return (
    <section data-section="auto" className="flex min-h-0 flex-[2] flex-col">
      <SectionHeader title={t("events.auto")}>
        <span
          data-ui="label"
          data-auto-monitor={state ?? "unknown"}
          className="flex min-w-0 flex-1 items-center justify-end gap-1 text-[11px] text-muted-foreground"
        >
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              TONE_CLASS[monitorTone(state)]
            )}
          />
          <span className={cn("truncate", state === "error" && "text-danger")}>
            {stateKey ? t(stateKey) : "—"}
          </span>
          {monitor?.replay ? (
            <span className="shrink-0 text-accent">{t("monitor.replay")}</span>
          ) : null}
        </span>
        <Button
          data-ui="control"
          data-auto-open-dir
          size="icon-xs"
          variant="ghost"
          aria-label={t("monitor.open_folder")}
          title={t("monitor.open_folder")}
          onClick={() => {
            void engine.openAutoEventsDir().catch(() => undefined)
          }}
        >
          <FolderOpenIcon className="size-3.5" />
        </Button>
      </SectionHeader>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        {items.length === 0 ? (
          <div
            data-auto-empty
            className="flex h-full flex-col items-center justify-center gap-1 px-3 text-center"
          >
            <p className="text-muted-foreground">{t("monitor.none")}</p>
            {monitorActive(state) ? null : (
              <>
                <p className="text-[11px] text-dim">{t("monitor.none_hint")}</p>
                <Button
                  data-ui="control"
                  data-auto-start
                  size="xs"
                  variant="outline"
                  className="mt-1"
                  onClick={() => {
                    void engine
                      .monitor({ type: "monitor_start" })
                      .catch(() => undefined)
                  }}
                >
                  {t("monitor.start")}
                </Button>
              </>
            )}
          </div>
        ) : (
          items.map((item) => (
            <AutoRow
              key={item.id}
              item={item}
              unread={isUnread(item, baseline)}
              opened={opened === item.id}
              onOpen={() => {
                events.open({ kind: "open_auto_event", id: item.id })
                actions.showOnMap({
                  lat: item.origin.lat,
                  lon: item.origin.lon,
                })
              }}
              onShare={() => {
                if (opened !== item.id) {
                  events.open({ kind: "open_auto_event", id: item.id })
                  actions.openModal({
                    kind: "share_report",
                    waitAutoId: item.id,
                  })
                } else {
                  actions.openModal({ kind: "share_report" })
                }
              }}
              onDelete={() =>
                actions.openModal({ kind: "delete_auto", event: item })
              }
            />
          ))
        )}
      </div>
    </section>
  )
}

const CHIP_CLASS: Record<AutoEventItem["status"], string> = {
  open: "border-accent/60 text-accent",
  final: "border-border text-foreground",
  withdrawn: "border-border text-muted-foreground",
}

function AutoRow({
  item,
  unread,
  opened,
  onOpen,
  onShare,
  onDelete,
}: {
  item: AutoEventItem
  unread: boolean
  opened: boolean
  onOpen: () => void
  onShare: () => void
  onDelete: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const chip = statusChip(item)
  const place = placeText(item)
  const withdrawn = item.status === "withdrawn"
  return (
    <div
      className={cn(
        "group relative flex w-full min-w-0 items-stretch border-b hover:bg-raised",
        opened && "bg-raised",
        withdrawn && "opacity-50"
      )}
    >
      {opened ? (
        <span className="pointer-events-none absolute inset-y-0 left-0 w-[2px] bg-accent" />
      ) : null}
      <button
        type="button"
        data-ui="control"
        data-auto={item.id}
        data-status={item.status}
        data-auto-unread={unread ? "true" : "false"}
        data-opened={opened ? "true" : "false"}
        title={`${place} · ${t("monitor.open_hint")}`}
        className="relative flex min-w-0 flex-1 flex-col gap-0.5 py-1 pr-1 pl-3 text-left disabled:opacity-50"
        onClick={onOpen}
      >
        <span
          data-auto-dot={unread ? "true" : "false"}
          title={unread ? t("monitor.unread") : undefined}
          className={cn(
            "absolute top-[11px] left-[4px] size-1.5 rounded-full",
            unread ? "bg-accent" : "bg-transparent"
          )}
        />
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="inline-flex h-4 shrink-0 items-center justify-center rounded-[2px] bg-raised px-1 font-mono whitespace-nowrap">
            {magnitudeBadge(item)}
          </span>
          <span className="min-w-0 flex-1 truncate font-mono text-[11px] whitespace-nowrap text-muted-foreground">
            {originStamp(item.origin.time, offsetSeconds)}
          </span>
          <span
            data-auto-chip={item.status}
            className={cn(
              "inline-flex h-4 shrink-0 items-center rounded-[2px] border px-1 text-[11px] whitespace-nowrap",
              CHIP_CLASS[item.status]
            )}
          >
            {fill(t(chip.key), chip.args)}
          </span>
        </span>
        <span className="flex min-w-0 items-center gap-1.5">
          <span data-auto-place className="min-w-0 flex-1 truncate">
            {place}
          </span>
          <span
            data-auto-facts
            className="flex shrink-0 items-center gap-1.5 font-mono text-[11px] whitespace-nowrap text-muted-foreground"
          >
            <span title={t("monitor.depth")}>
              {depthText(item.origin.depth_km)}
            </span>
            <span title={t("monitor.quality")}>
              {item.origin.quality || "—"}
            </span>
            <span
              title={fill(t("monitor.picks_tip"), {
                picks: String(item.picks),
                stations: String(item.stations),
              })}
            >
              {picksText(item)}
            </span>
          </span>
        </span>
      </button>
      <div className="flex shrink-0 items-center gap-0.5 pr-1">
        <Button
          data-ui="control"
          data-auto-share={item.id}
          size="icon-xs"
          variant="ghost"
          aria-label={t("share.button")}
          title={t("share.button")}
          className="text-muted-foreground opacity-60 hover:text-foreground hover:opacity-100 focus-visible:opacity-100 group-hover:opacity-100"
          onClick={(e) => {
            e.stopPropagation()
            onShare()
          }}
        >
          <Share2Icon className="size-3.5" />
        </Button>
        <Button
          data-ui="control"
          data-auto-delete={item.id}
          size="icon-xs"
          variant="ghost"
          aria-label={t("monitor.delete")}
          title={t("monitor.delete")}
          className="text-muted-foreground opacity-60 hover:text-danger hover:opacity-100 focus-visible:opacity-100 group-hover:opacity-100"
          onClick={(e) => {
            e.stopPropagation()
            onDelete()
          }}
        >
          <Trash2Icon className="size-3.5" />
        </Button>
      </div>
    </div>
  )
}

function CatalogSection() {
  const { t } = useLocale()
  const mode = useAppMode()
  const catalog = useSessionSelector((state) => state.catalog)
  const loadedCatalogId = useSessionSelector(
    (state) => state.event?.reference?.catalog_id ?? null
  )
  const events = useEventActions()
  const { offsetSeconds } = useTimeZone()
  const [open, setOpen] = useState(false)
  const loading = catalog?.state === "loading"
  const failed = catalog?.message != null
  const count = catalog?.items.length ?? 0
  const status =
    loading && count === 0
      ? t("catalog.loading")
      : catalog?.message
        ? fill(t(catalog.message.key), catalog.message.args)
        : catalog
          ? fill(t("catalog.updated_at"), {
              time: localStamp(catalog.fetched_at, offsetSeconds),
            })
          : t("catalog.loading")
  const refresh = () => events.command({ type: "refresh_catalog" })
  return (
    <section
      data-section="catalog"
      data-open={open ? "true" : "false"}
      className={cn(
        "flex flex-col border-t",
        open ? "min-h-0 flex-[2]" : "shrink-0"
      )}
    >
      <SectionHeader
        title={t("events.catalog")}
        open={open}
        onToggle={() => setOpen((v) => !v)}
      >
        <span
          className="min-w-0 flex-1 truncate text-[11px] text-dim"
          title={t("catalog.source")}
        >
          {t("catalog.source")}
        </span>
        {count > 0 ? (
          <span className="shrink-0 rounded-[2px] bg-raised px-1 font-mono text-[10px] text-muted-foreground tabular-nums">
            {count}
          </span>
        ) : null}
        <Button
          data-ui="control"
          data-catalog-refresh
          size="icon-xs"
          variant="ghost"
          aria-label={t("catalog.refresh")}
          title={t("catalog.refresh")}
          disabled={loading}
          onClick={refresh}
        >
          <RefreshCwIcon className={cn(loading && "animate-spin")} />
        </Button>
      </SectionHeader>
      {open ? (
        <>
          <div className="flex shrink-0 items-start gap-1 px-2 py-1">
            <p
              data-ui="label"
              data-catalog-status
              className={cn(
                "min-w-0 flex-1 text-[11px] break-words",
                failed ? "text-danger" : "text-muted-foreground"
              )}
            >
              {status}
            </p>
            {failed ? (
              <Button
                data-ui="control"
                data-catalog-retry
                size="xs"
                variant="outline"
                onClick={refresh}
              >
                {t("catalog.retry")}
              </Button>
            ) : null}
          </div>
          <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
            {catalog?.state === "ready" && count === 0 ? (
              <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
                {t("catalog.none")}
              </p>
            ) : (
              catalog?.items.map((item) => (
                <CatalogRow
                  key={item.id}
                  item={item}
                  loaded={loadedCatalogId === item.id}
                  onOpen={() => {
                    if (mode === "manual") {
                      window.dispatchEvent(
                        new CustomEvent("qn:history-pick-time", {
                          detail: {
                            t0: item.time - 60,
                            t1: item.time + 240,
                          },
                        })
                      )
                    } else {
                      events.open({ kind: "load_catalog_event", id: item.id })
                    }
                  }}
                />
              ))
            )}
          </div>
        </>
      ) : null}
    </section>
  )
}

function CatalogRow({
  item,
  loaded,
  onOpen,
}: {
  item: CatalogItem
  loaded: boolean
  onOpen: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const depth =
    item.depth_km === null || !Number.isFinite(item.depth_km)
      ? null
      : `${fixed(item.depth_km, 1)} km`
  return (
    <button
      type="button"
      data-ui="control"
      data-catalog={item.id}
      data-loaded={loaded ? "true" : "false"}
      title={item.place}
      className={cn(
        "relative flex w-full min-w-0 flex-col gap-0.5 border-b px-2 py-1 text-left hover:bg-raised disabled:opacity-50",
        loaded && "bg-raised"
      )}
      onClick={onOpen}
    >
      {loaded ? (
        <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
      ) : null}
      <span className="flex min-w-0 items-center gap-1.5">
        <span className="inline-flex h-4 w-11 shrink-0 items-center justify-center rounded-[2px] bg-raised font-mono">
          {magnitudeText(item.magnitude)}
        </span>
        <span className="shrink-0 font-mono whitespace-nowrap text-muted-foreground">
          {localStamp(item.time, offsetSeconds).slice(5)}
        </span>
        {depth ? (
          <span
            className="min-w-0 flex-1 truncate text-right font-mono text-muted-foreground"
            title={fill(t("catalog.depth"), { km: fixed(item.depth_km, 1) })}
          >
            {depth}
          </span>
        ) : null}
      </span>
      <span className="block truncate">{item.place}</span>
    </button>
  )
}

function SavedSection() {
  const { t } = useLocale()
  const saved = useSessionSelector(savedEventsOf)
  const eventPath = useSessionSelector((state) => state.event?.path ?? null)
  const engine = useEngine()
  const events = useEventActions()
  const asked = useRef(false)
  const [open, setOpen] = useState(false)
  const count = saved?.items.length ?? 0

  // The engine sends the list at startup; ask once if it has not arrived.
  useEffect(() => {
    if (saved || asked.current) {
      return
    }
    asked.current = true
    void engine.event({ type: "list_saved_events" }).catch(() => undefined)
  }, [engine, saved])

  return (
    <section
      data-section="saved"
      data-open={open ? "true" : "false"}
      className={cn(
        "flex flex-col border-t",
        open ? "min-h-0 flex-[2]" : "shrink-0"
      )}
    >
      <SectionHeader
        title={t("events.saved")}
        open={open}
        onToggle={() => setOpen((v) => !v)}
      >
        <span
          data-saved-dir
          className="min-w-0 flex-1 truncate text-left text-[11px] text-dim"
          title={saved?.dir ?? ""}
          dir="rtl"
        >
          <bdi>{saved?.dir ?? ""}</bdi>
        </span>
        {count > 0 ? (
          <span className="shrink-0 rounded-[2px] bg-raised px-1 font-mono text-[10px] text-muted-foreground tabular-nums">
            {count}
          </span>
        ) : null}
        <Button
          data-ui="control"
          data-saved-open-dir
          size="icon-xs"
          variant="ghost"
          aria-label={t("monitor.open_folder")}
          title={t("monitor.open_folder")}
          onClick={() => {
            void engine.openSavedEventsDir().catch(() => undefined)
          }}
        >
          <FolderOpenIcon className="size-3.5" />
        </Button>
        <Button
          data-ui="control"
          size="icon-xs"
          variant="ghost"
          aria-label={t("events.saved_refresh")}
          title={t("events.saved_refresh")}
          onClick={() => events.command({ type: "list_saved_events" })}
        >
          <RefreshCwIcon />
        </Button>
      </SectionHeader>
      {open ? (
        <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
          {!saved || count === 0 ? (
            <p className="flex h-full items-center justify-center px-3 text-center text-muted-foreground">
              {saved ? t("events.saved_none") : t("events.saved_loading")}
            </p>
          ) : (
            saved.items.map((item) => (
              <SavedRow
                key={item.path}
                item={item}
                current={eventPath != null && item.path.endsWith(eventPath)}
                onOpen={() =>
                  events.open({ kind: "open_event", path: item.path })
                }
              />
            ))
          )}
        </div>
      ) : null}
    </section>
  )
}

function SavedRow({
  item,
  current,
  onOpen,
}: {
  item: SavedEvent
  current: boolean
  onOpen: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  return (
    <button
      type="button"
      data-ui="control"
      data-saved={item.path}
      data-current={current ? "true" : "false"}
      title={item.path}
      className={cn(
        "relative flex w-full min-w-0 flex-col gap-0.5 border-b px-2 py-1 text-left hover:bg-raised disabled:opacity-50",
        current && "bg-raised"
      )}
      onClick={onOpen}
    >
      {current ? (
        <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
      ) : null}
      <span className="flex min-w-0 items-center gap-1.5">
        <span className="inline-flex h-4 w-11 shrink-0 items-center justify-center rounded-[2px] bg-raised font-mono">
          {magnitudeText(item.magnitude, item.mag_type)}
        </span>
        <span className="shrink-0 font-mono whitespace-nowrap text-muted-foreground">
          {localStamp(item.time, offsetSeconds).slice(5)}
        </span>
        <span className="min-w-0 flex-1 truncate text-right text-muted-foreground">
          {fill(t("events.saved_picks"), { n: String(item.n_picks) })}
        </span>
      </span>
      <span className="block truncate font-mono">{item.name}</span>
    </button>
  )
}

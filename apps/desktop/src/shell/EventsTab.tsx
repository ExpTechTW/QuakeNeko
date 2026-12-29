import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react"
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  FolderOpenIcon,
  RefreshCwIcon,
  Share2Icon,
  Trash2Icon,
  WavesIcon,
  XIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type {
  AutoEventItem,
  CatalogItem,
  CatalogView,
  SavedEvent,
} from "@/engine/client.ts"
import { fixed, localStamp } from "@/event/format.ts"
import { locatedEventRows, magnitudeRowTitle, rowDepth } from "@/event/list.ts"
import { MagnitudeWarning } from "@/event/MagnitudeWarning.tsx"
import { magnitudeWarnings } from "@/event/panel.ts"
import { useGoToEvent } from "@/event/useGoToEvent.ts"
import { fill } from "@/i18n/index.ts"
import {
  depthText,
  latLonText,
  magnitudeBadge,
  magnitudeLabel,
  monitorActive,
  monitorStateKey,
  monitorTone,
  originStamp,
  picksText,
  placeText,
  statusChip,
} from "@/monitor/format.ts"
import { reviewedAutoIds, savedEpicentre } from "@/monitor/reviewed.ts"
import { isUnread, unreadAutoCount } from "@/monitor/unread.ts"
import {
  EVENT_GROUPS,
  groupCounts,
  groupErrors,
  monitorFailure,
  type EventGroup,
  type GroupError,
} from "@/panes/eventSummary.ts"
import { useReviewOpenEvent } from "@/panes/useOpenInManual.ts"
import {
  useActions,
  useAppMode,
  useEngine,
  useEventActions,
  useLocale,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { reviewWindow } from "@/state/review.ts"
import { useOpenTsunami } from "@/tsunami/open.ts"
import { cn } from "cn"
import { TONE_CLASS } from "./MonitorControl.tsx"

/**
 * The manual window's 定位 tab: 本次偵測, then 目錄 (USGS catalogue) and
 * 已儲存 (the event folder), both folded until opened. The live window's
 * 事件 column is `EventGroupFilter` and `LiveEventLists` below. A row click
 * in any of them points the map's camera at its event (`focusMap`) and
 * leaves the left panel alone (docs/DESIGN.md principle 5): 地圖 shows it
 * when the user opens it.
 */
export function EventsTab() {
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <DetectedSection />
      <CatalogSection />
      <SavedSection />
    </div>
  )
}

/** The label of each group of the live 事件 column. */
const GROUP_LABEL: Record<EventGroup, string> = {
  auto: "events.auto",
  catalog: "events.catalog",
  saved: "live.events.group_saved",
}

/**
 * `Enter` on the open event's row reviews it (`審閱 ⏎`); on any other row
 * it does what a click does.
 */
function reviewOnEnter(
  selected: boolean,
  onReview: (() => void) | undefined
): ((key: KeyboardEvent<HTMLButtonElement>) => void) | undefined {
  if (!selected || !onReview) {
    return undefined
  }
  return (key) => {
    if (
      key.key === "Enter" &&
      !key.altKey &&
      !key.ctrlKey &&
      !key.metaKey &&
      !key.shiftKey
    ) {
      key.preventDefault()
      if (!key.repeat) {
        onReview()
      }
    }
  }
}

/** The text of a group's failure. */
function errorText(error: GroupError, t: (key: string) => string): string {
  if (error.message) {
    return fill(t(error.message.key), error.message.args)
  }
  return error.text ?? t("monitor.state_error")
}

/**
 * The live 事件 column's segmented filter, `自動 n │ 目錄 n │ 已存 n`: every
 * group always present with its count. A failed group carries ✕ (its error
 * line says why, `GroupErrorLines`); 自動 carries the unread count while its
 * list is not shown. It also asks once for the saved list when it has not
 * arrived, so 已存 counts before it is opened.
 */
export function EventGroupFilter({
  group,
  onChange,
}: {
  group: EventGroup
  onChange: (group: EventGroup) => void
}) {
  const { t } = useLocale()
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const catalog = useSessionSelector((state) => state.catalog)
  const saved = useSessionSelector((state) => state.savedEvents)
  const failure = useSessionSelector((state) => monitorFailure(state.monitor))
  const autoSeen = useWorkspace((state) => state.autoSeen)
  useAskSavedOnce()
  const counts = groupCounts({ autoEvents, catalog, saved })
  const errors = groupErrors(catalog, failure)
  const unread = group === "auto" ? 0 : unreadAutoCount(autoEvents, autoSeen)
  return (
    <Segmented<EventGroup>
      data-event-groups
      aria-label={t("live.events.filter")}
      value={group}
      className="flex shrink-0 items-center gap-0.5"
    >
      {EVENT_GROUPS.map((id) => {
        const error = errors[id]
        return (
          <SegmentedItem
            key={id}
            value={id}
            data-ui="control"
            data-event-group={id}
            title={error ? errorText(error, t) : undefined}
            onClick={() => onChange(id)}
          >
            <span>{t(GROUP_LABEL[id])}</span>
            <span
              data-group-count
              className="font-mono text-micro text-muted-foreground tabular-nums"
            >
              {counts[id]}
            </span>
            {error ? (
              <XIcon data-group-failed className="size-3 text-danger" />
            ) : null}
            {id === "auto" && unread > 0 ? (
              <span
                data-auto-badge
                title={t("monitor.unread")}
                className="inline-flex h-[calc(var(--ui-font-micro)+4px)] min-w-[calc(var(--ui-font-micro)+4px)] items-center justify-center rounded-full bg-accent px-1 font-mono text-micro leading-none text-accent-foreground"
              >
                {unread > 99 ? "99+" : unread}
              </span>
            ) : null}
          </SegmentedItem>
        )
      })}
    </Segmented>
  )
}

/**
 * The live 事件 column under its filter: the error line of every failed
 * group not shown (the shown one says it in its own header), then the
 * chosen group's header and list. Each list shows an empty state when it
 * has no rows; nothing here appears or goes by itself.
 */
export function LiveEventLists({ group }: { group: EventGroup }) {
  const onReview = useReviewOpenEvent()
  return (
    <>
      <GroupErrorLines group={group} />
      {group === "auto" ? (
        <AutoSection onReview={onReview} />
      ) : group === "catalog" ? (
        <LiveCatalogSection onReview={onReview} />
      ) : (
        <LiveSavedSection onReview={onReview} />
      )}
    </>
  )
}

/** `目錄：✕ HTTP 502 [重試]` for each failed group other than the shown one. */
function GroupErrorLines({ group }: { group: EventGroup }) {
  const { t } = useLocale()
  const catalog = useSessionSelector((state) => state.catalog)
  const failure = useSessionSelector((state) => monitorFailure(state.monitor))
  const events = useEventActions()
  const errors = groupErrors(catalog, failure)
  const shown = EVENT_GROUPS.filter((id) => id !== group && errors[id])
  if (shown.length === 0) {
    return null
  }
  return (
    <div data-group-errors className="flex shrink-0 flex-col border-b">
      {shown.map((id) => {
        const error = errors[id]
        if (!error) {
          return null
        }
        const text = fill(t("live.events.group_error"), {
          group: t(GROUP_LABEL[id]),
          text: errorText(error, t),
        })
        return (
          <div
            key={id}
            data-group-error={id}
            className="flex min-h-(--list-row) min-w-0 items-center gap-1 px-2 py-0.5"
          >
            <XIcon className="size-3 shrink-0 text-danger" />
            <span
              data-ui="label"
              title={text}
              className="min-w-0 flex-1 truncate text-ui-sm text-danger"
            >
              {text}
            </span>
            {id === "catalog" ? (
              <Button
                data-ui="control"
                data-catalog-retry
                size="xs"
                variant="outline"
                onClick={() => events.command({ type: "refresh_catalog" })}
              >
                {t("catalog.retry")}
              </Button>
            ) : null}
          </div>
        )
      })}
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
  const { goTo } = useGoToEvent()
  const event = useSessionSelector((state) => state.event)
  const locked = event?.pending != null
  const rows = event ? locatedEventRows(event) : []

  return (
    <section data-section="detected" className="flex min-h-0 flex-[2] flex-col">
      <SectionHeader title={t("events.detected")}>
        {rows.length > 0 ? (
          <span className="ml-auto font-mono text-ui-sm text-muted-foreground tabular-nums">
            {fill(t("events.multi_count"), { n: String(rows.length) })}
          </span>
        ) : null}
      </SectionHeader>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        {rows.length === 0 ? (
          <p className="flex h-full items-center justify-center px-3 text-center text-ui-sm text-muted-foreground">
            {t("events.detected_none")}
          </p>
        ) : (
          rows.map((row) => {
            const stamp = localStamp(row.time, offsetSeconds)
            const coords =
              row.lat !== null && row.lon !== null
                ? latLonText(row.lat, row.lon)
                : null
            return (
              <button
                key={row.id}
                type="button"
                tabIndex={0}
                data-ui="control"
                data-detected={row.id}
                data-current={row.current ? "true" : "false"}
                disabled={locked}
                className={cn(
                  "relative flex w-full min-w-0 flex-col gap-0.5 border-b py-1.5 pr-2 pl-2.5 text-left hover:bg-raised disabled:opacity-50",
                  row.current && "bg-raised"
                )}
                onClick={() => {
                  goTo(row)
                  actions.setEventPanel({ tab: "event", collapsed: false })
                  actions.focusMap(
                    row.lat !== null && row.lon !== null
                      ? { lat: row.lat, lon: row.lon }
                      : null
                  )
                }}
              >
                {row.current ? (
                  <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
                ) : null}
                <span className="flex min-w-0 items-center gap-1.5 font-mono text-ui-sm tabular-nums">
                  <span
                    className={cn(
                      "inline-flex h-[calc(var(--list-row)-8px)] min-w-6 shrink-0 items-center justify-center rounded-[2px] px-1 text-micro font-semibold",
                      row.current
                        ? "bg-accent text-accent-foreground"
                        : "bg-raised text-muted-foreground"
                    )}
                  >
                    {row.label}
                  </span>
                  <span
                    title={magnitudeRowTitle(row, t) ?? undefined}
                    className="inline-flex h-[calc(var(--list-row)-8px)] shrink-0 items-center rounded-[2px] bg-panel px-1 font-semibold"
                  >
                    {row.magnitude}
                  </span>
                  <MagnitudeWarning
                    warnings={row.magnitudeWarnings}
                    t={t}
                    inButton
                  />
                  <span className="min-w-0 flex-1 truncate text-muted-foreground">
                    {row.time === null ? "—" : stamp.slice(5)}
                  </span>
                  <span className="shrink-0 text-muted-foreground">
                    {row.quality}
                  </span>
                </span>
                <span className="flex min-w-0 items-center justify-between gap-2 pl-7 font-mono text-micro text-muted-foreground tabular-nums">
                  <span className="min-w-0 truncate">
                    {coords ? `${coords} · ` : ""}
                    {rowDepth(row, t)}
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
        "flex h-(--list-row) shrink-0 items-center gap-1 px-2",
        open !== false && "border-b"
      )}
    >
      {collapsible ? (
        <button
          type="button"
          tabIndex={0}
          data-ui="control"
          aria-expanded={open}
          onClick={onToggle}
          className="-ml-1 flex shrink-0 items-center gap-0.5 rounded-[2px] px-1 py-0.5 text-ui-sm font-medium text-muted-foreground hover:bg-raised hover:text-foreground"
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
 * The 自動 group of the live 事件 column: the auto monitor's events, newest
 * first (docs/DESIGN.md, 事件 column), under a header with the monitor
 * state. This component lives only while the group is shown: the unread
 * dots compare with what was seen before it opened, and everything listed
 * counts as seen. A row whose event a saved event was reviewed from shows
 * `已審閱` (the saved list, which every window refreshes after a save).
 */
function AutoSection({ onReview }: { onReview: () => void }) {
  const { t } = useLocale()
  const engine = useEngine()
  const openTsunami = useOpenTsunami()
  const opened = useSessionSelector((state) => state.event?.auto_id ?? null)
  const items = useSessionSelector((state) => state.autoEvents)
  const state = useSessionSelector((session) => session.monitor?.state ?? null)
  const failure = useSessionSelector((session) =>
    monitorFailure(session.monitor)
  )
  const replaying = useSessionSelector(
    (session) => (session.monitor?.replay ?? null) !== null
  )
  const saved = useSessionSelector((state) => state.savedEvents)
  const reviewed = useMemo(() => reviewedAutoIds(saved?.items), [saved])
  const events = useEventActions()
  const actions = useActions()
  const store = useWorkspaceStore()
  const [baseline] = useState(() => store.getState().autoSeen)
  const stateKey = monitorStateKey(state)

  useEffect(() => {
    actions.markAutoSeen(items)
  }, [actions, items])

  return (
    <section data-section="auto" className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-(--list-row) shrink-0 items-center gap-1 border-b px-2">
        <span
          data-ui="label"
          data-auto-monitor={state ?? "unknown"}
          title={failure || undefined}
          className="flex min-w-0 flex-1 items-center gap-1 text-ui-sm text-muted-foreground"
        >
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              TONE_CLASS[monitorTone(state)]
            )}
          />
          <span className={cn("shrink-0", state === "error" && "text-danger")}>
            {stateKey ? t(stateKey) : "—"}
          </span>
          {failure ? (
            <span data-auto-error className="min-w-0 truncate text-danger">
              {failure}
            </span>
          ) : null}
          {replaying ? (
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
      </div>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        {items.length === 0 ? (
          <div
            data-auto-empty
            className="flex h-full flex-col items-center justify-center gap-1 px-3 text-center"
          >
            <p className="text-muted-foreground">{t("monitor.none")}</p>
            {monitorActive(state) ? null : (
              <>
                <p className="text-ui-sm text-muted-foreground">
                  {t("monitor.none_hint")}
                </p>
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
              reviewed={reviewed.has(item.id)}
              onOpen={() => {
                events.open({ kind: "open_auto_event", id: item.id })
                actions.focusMap({
                  lat: item.origin.lat,
                  lon: item.origin.lon,
                })
              }}
              onReview={onReview}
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
              onTsunami={() => openTsunami({ kind: "auto", id: item.id })}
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

/** The status chip's look: an automatic event's status, else neutral. */
export function statusChipClass(
  status: AutoEventItem["status"] | null
): string {
  return status ? CHIP_CLASS[status] : "border-border text-muted-foreground"
}

function AutoRow({
  item,
  unread,
  opened,
  reviewed,
  onOpen,
  onReview,
  onShare,
  onTsunami,
  onDelete,
}: {
  item: AutoEventItem
  unread: boolean
  opened: boolean
  /** A saved event was reviewed from it (`reviewedAutoIds`). */
  reviewed: boolean
  onOpen: () => void
  onReview: () => void
  onShare: () => void
  onTsunami: () => void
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
        tabIndex={0}
        data-ui="control"
        data-auto={item.id}
        data-status={item.status}
        data-auto-unread={unread ? "true" : "false"}
        data-opened={opened ? "true" : "false"}
        data-auto-reviewed={reviewed ? "true" : "false"}
        title={`${place} · ${t("monitor.open_hint")}`}
        className="relative flex min-w-0 flex-1 flex-col gap-0.5 py-1 pr-1 pl-3 text-left disabled:opacity-50"
        onClick={onOpen}
        onKeyDown={reviewOnEnter(opened, onReview)}
      >
        <span
          data-auto-dot={unread ? "true" : "false"}
          title={unread ? t("monitor.unread") : undefined}
          className={cn(
            "absolute top-[calc(var(--list-row)/2-1px)] left-[4px] size-1.5 rounded-full",
            unread ? "bg-accent" : "bg-transparent"
          )}
        />
        <span className="flex min-w-0 items-center gap-1.5">
          <span
            title={
              item.magnitude?.lower_bound === true
                ? t("event.mag_lower_bound")
                : undefined
            }
            className="inline-flex h-[calc(var(--list-row)-8px)] shrink-0 items-center justify-center rounded-[2px] bg-raised px-1 font-mono whitespace-nowrap"
          >
            {magnitudeBadge(item)}
          </span>
          <MagnitudeWarning
            warnings={magnitudeWarnings(item.magnitude)}
            t={t}
            inButton
          />
          <span className="min-w-0 flex-1 truncate font-mono text-ui-sm whitespace-nowrap text-muted-foreground">
            {originStamp(item.origin.time, offsetSeconds)}
          </span>
          {reviewed ? (
            <span
              role="img"
              data-auto-reviewed-chip
              aria-label={t("live.events.reviewed_tip")}
              title={t("live.events.reviewed_tip")}
              className="inline-flex h-[calc(var(--list-row)-8px)] shrink-0 items-center gap-0.5 rounded-[2px] border border-ok/40 px-1 text-ui-sm whitespace-nowrap text-ok"
            >
              <CheckIcon aria-hidden className="size-3 shrink-0" />
              {t("live.events.reviewed")}
            </span>
          ) : null}
          <span
            data-auto-chip={item.status}
            className={cn(
              "inline-flex h-[calc(var(--list-row)-8px)] shrink-0 items-center rounded-[2px] border px-1 text-ui-sm whitespace-nowrap",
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
            className="flex shrink-0 items-center gap-1.5 font-mono text-ui-sm whitespace-nowrap text-muted-foreground"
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
          className="text-muted-foreground opacity-60 group-hover:opacity-100 hover:text-foreground hover:opacity-100 focus-visible:opacity-100"
          onClick={(e) => {
            e.stopPropagation()
            onShare()
          }}
        >
          <Share2Icon className="size-3.5" />
        </Button>
        <Button
          data-ui="control"
          data-auto-tsunami={item.id}
          size="icon-xs"
          variant="ghost"
          aria-label={t("tsunami.from_event_menu")}
          title={t("tsunami.from_event_menu")}
          className="text-muted-foreground opacity-60 group-hover:opacity-100 hover:text-foreground hover:opacity-100 focus-visible:opacity-100"
          onClick={(e) => {
            e.stopPropagation()
            onTsunami()
          }}
        >
          <WavesIcon className="size-3.5" />
        </Button>
        <Button
          data-ui="control"
          data-auto-delete={item.id}
          size="icon-xs"
          variant="ghost"
          aria-label={t("monitor.delete")}
          title={t("monitor.delete")}
          className="text-muted-foreground opacity-60 group-hover:opacity-100 hover:text-danger hover:opacity-100 focus-visible:opacity-100"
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

/**
 * The catalogue's state for its header: loading, failed, the status line
 * (loading, its failure, or when it was fetched) and the refresh action,
 * which is also its 重試.
 */
function useCatalog() {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const catalog = useSessionSelector((state) => state.catalog)
  const events = useEventActions()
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
  return { catalog, loading, failed, count, status, refresh }
}

/** The catalogue's refresh button (its icon spins while it loads). */
function CatalogRefresh({
  loading,
  refresh,
}: {
  loading: boolean
  refresh: () => void
}) {
  const { t } = useLocale()
  return (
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
  )
}

/** The catalogue's status line, in the danger colour with 重試 when the fetch failed. */
function CatalogStatus({
  status,
  failed,
  refresh,
}: {
  status: string
  failed: boolean
  refresh: () => void
}) {
  const { t } = useLocale()
  return (
    <div className="flex shrink-0 items-start gap-1 px-2 py-1">
      <p
        data-ui="label"
        data-catalog-status
        className={cn(
          "min-w-0 flex-1 text-ui-sm break-words",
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
  )
}

/**
 * The catalogue's rows, or its empty state once fetched. A row loads its
 * earthquake in the live window; in the manual window it sets the 歷史
 * source's time instead. Either way it points the map's camera at the
 * epicentre. `onReview` (live): `Enter` on the loaded row reviews it.
 */
function CatalogRows({
  catalog,
  onReview,
}: {
  catalog: CatalogView | null
  onReview?: () => void
}) {
  const { t } = useLocale()
  const mode = useAppMode()
  const actions = useActions()
  const events = useEventActions()
  const loadedCatalogId = useSessionSelector(
    (state) => state.event?.reference?.catalog_id ?? null
  )
  if (catalog?.state === "ready" && catalog.items.length === 0) {
    return (
      <p
        data-catalog-empty
        className="flex h-full items-center justify-center px-3 text-center text-muted-foreground"
      >
        {t("catalog.none")}
      </p>
    )
  }
  return (
    <>
      {catalog?.items.map((item) => (
        <CatalogRow
          key={item.id}
          item={item}
          loaded={loadedCatalogId === item.id}
          onReview={onReview}
          onOpen={() => {
            actions.focusMap({ lat: item.lat, lon: item.lon })
            if (mode === "manual") {
              window.dispatchEvent(
                new CustomEvent("qn:history-pick-time", {
                  detail: reviewWindow(item.time),
                })
              )
            } else {
              events.open({ kind: "load_catalog_event", id: item.id })
            }
          }}
        />
      ))}
    </>
  )
}

function CatalogSection() {
  const { t } = useLocale()
  const { catalog, loading, failed, count, status, refresh } = useCatalog()
  const [open, setOpen] = useState(false)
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
          className="min-w-0 flex-1 truncate text-ui-sm text-muted-foreground"
          title={t("catalog.source")}
        >
          {t("catalog.source")}
        </span>
        {count > 0 ? (
          <span className="shrink-0 rounded-[2px] bg-raised px-1 font-mono text-micro text-muted-foreground tabular-nums">
            {count}
          </span>
        ) : null}
        <CatalogRefresh loading={loading} refresh={refresh} />
      </SectionHeader>
      {open ? (
        <>
          <CatalogStatus status={status} failed={failed} refresh={refresh} />
          <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
            <CatalogRows catalog={catalog} />
          </div>
        </>
      ) : null}
    </section>
  )
}

/**
 * The 目錄 group of the live 事件 column: the catalogue source and refresh,
 * the status line (its failure with 重試), then the rows.
 */
function LiveCatalogSection({ onReview }: { onReview: () => void }) {
  const { t } = useLocale()
  const { catalog, loading, failed, status, refresh } = useCatalog()
  return (
    <section data-section="catalog" className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-(--list-row) shrink-0 items-center gap-1 px-2">
        <span
          data-ui="label"
          className="min-w-0 flex-1 truncate text-ui-sm text-muted-foreground"
          title={t("catalog.source")}
        >
          {t("catalog.source")}
        </span>
        <CatalogRefresh loading={loading} refresh={refresh} />
      </div>
      <div className="shrink-0 border-b">
        <CatalogStatus status={status} failed={failed} refresh={refresh} />
      </div>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        <CatalogRows catalog={catalog} onReview={onReview} />
      </div>
    </section>
  )
}

function CatalogRow({
  item,
  loaded,
  onOpen,
  onReview,
}: {
  item: CatalogItem
  loaded: boolean
  onOpen: () => void
  onReview?: () => void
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
      tabIndex={0}
      data-ui="control"
      data-catalog={item.id}
      data-loaded={loaded ? "true" : "false"}
      title={item.place}
      className={cn(
        "relative flex w-full min-w-0 flex-col gap-0.5 border-b px-2 py-1 text-left hover:bg-raised disabled:opacity-50",
        loaded && "bg-raised"
      )}
      onClick={onOpen}
      onKeyDown={reviewOnEnter(loaded, onReview)}
    >
      {loaded ? (
        <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
      ) : null}
      <span className="flex min-w-0 items-center gap-1.5">
        <span className="inline-flex h-[calc(var(--list-row)-8px)] min-w-11 shrink-0 items-center justify-center rounded-[2px] bg-raised px-1 font-mono">
          {magnitudeLabel(item.magnitude, item.mag_type)}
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

/** The engine sends the saved list at startup; this asks once if it has not arrived. */
function useAskSavedOnce() {
  const saved = useSessionSelector((state) => state.savedEvents)
  const engine = useEngine()
  const asked = useRef(false)
  useEffect(() => {
    if (saved || asked.current) {
      return
    }
    asked.current = true
    void engine.event({ type: "list_saved_events" }).catch(() => undefined)
  }, [engine, saved])
}

/**
 * The event folder's path, its open-folder and refresh buttons; `count`
 * (the manual section's header) adds how many it holds.
 */
function SavedHeaderTools({ count = 0 }: { count?: number }) {
  const { t } = useLocale()
  const saved = useSessionSelector((state) => state.savedEvents)
  const engine = useEngine()
  const events = useEventActions()
  return (
    <>
      <span
        data-saved-dir
        className="min-w-0 flex-1 truncate text-left text-ui-sm text-muted-foreground"
        title={saved?.dir ?? ""}
        dir="rtl"
      >
        <bdi>{saved?.dir ?? ""}</bdi>
      </span>
      {count > 0 ? (
        <span className="shrink-0 rounded-[2px] bg-raised px-1 font-mono text-micro text-muted-foreground tabular-nums">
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
    </>
  )
}

/**
 * The saved events, or the empty (or still loading) state. A row opens its
 * event and points the map's camera at its epicentre, when it has one.
 * `onReview` (live): `Enter` on the open event's row reviews it.
 */
function SavedRows({ onReview }: { onReview?: () => void }) {
  const { t } = useLocale()
  const saved = useSessionSelector((state) => state.savedEvents)
  const eventPath = useSessionSelector((state) => state.event?.path ?? null)
  const actions = useActions()
  const events = useEventActions()
  if (!saved || saved.items.length === 0) {
    return (
      <p
        data-saved-empty
        className="flex h-full items-center justify-center px-3 text-center text-muted-foreground"
      >
        {saved ? t("events.saved_none") : t("events.saved_loading")}
      </p>
    )
  }
  return (
    <>
      {saved.items.map((item) => (
        <SavedRow
          key={item.path}
          item={item}
          current={eventPath != null && item.path.endsWith(eventPath)}
          onReview={onReview}
          onOpen={() => {
            events.open({ kind: "open_event", path: item.path })
            actions.focusMap(savedEpicentre(item))
          }}
        />
      ))}
    </>
  )
}

function SavedSection() {
  const { t } = useLocale()
  const saved = useSessionSelector((state) => state.savedEvents)
  const [open, setOpen] = useState(false)
  const count = saved?.items.length ?? 0
  useAskSavedOnce()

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
        <SavedHeaderTools count={count} />
      </SectionHeader>
      {open ? (
        <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
          <SavedRows />
        </div>
      ) : null}
    </section>
  )
}

/** The 已存 group of the live 事件 column: the event folder, then its rows. */
function LiveSavedSection({ onReview }: { onReview: () => void }) {
  return (
    <section data-section="saved" className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-(--list-row) shrink-0 items-center gap-1 border-b px-2">
        <SavedHeaderTools />
      </div>
      <div data-scroll className="min-h-0 flex-1 overflow-y-auto">
        <SavedRows onReview={onReview} />
      </div>
    </section>
  )
}

function SavedRow({
  item,
  current,
  onOpen,
  onReview,
}: {
  item: SavedEvent
  current: boolean
  onOpen: () => void
  onReview?: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  return (
    <button
      type="button"
      tabIndex={0}
      data-ui="control"
      data-saved={item.path}
      data-current={current ? "true" : "false"}
      title={item.path}
      className={cn(
        "relative flex w-full min-w-0 flex-col gap-0.5 border-b px-2 py-1 text-left hover:bg-raised disabled:opacity-50",
        current && "bg-raised"
      )}
      onClick={onOpen}
      onKeyDown={reviewOnEnter(current, onReview)}
    >
      {current ? (
        <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
      ) : null}
      <span className="flex min-w-0 items-center gap-1.5">
        <span className="inline-flex h-[calc(var(--list-row)-8px)] min-w-11 shrink-0 items-center justify-center rounded-[2px] bg-raised px-1 font-mono">
          {magnitudeLabel(item.magnitude, item.mag_type)}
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

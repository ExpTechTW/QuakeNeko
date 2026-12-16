import { useMemo, useState, type RefObject } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon, Trash2Icon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { replaceRows } from "@/event/load.ts"
import { fill } from "@/i18n/index.ts"
import {
  useLocale,
  useSessionSelector,
  useWorkspace,
  useWorkspaceStore,
} from "@/state/provider.tsx"
import { cn } from "cn"
import {
  allChannelsOf,
  allVerticalsOf,
  availableBandsOf,
  availableSensorsOf,
  channelsOf,
  DEFAULT_CHANNEL_FILTER,
  sameChannelSet,
  selectChannels,
  shownStationsOf,
  type ChannelBandFilter,
  type ChannelComponentFilter,
  type ChannelFilterSpec,
  type ChannelSensorFilter,
} from "./channels.ts"

/**
 * Composable channel-combination popover used in both the left Channels tab
 * and the wave toolbar: freely combine Scope (all vs shown stations),
 * Component (All / Z / Horizontal), Sensor (All / Velocity / Accel),
 * Band (All / B / H / S-E), and Primary-instrument-only, or clear all rows.
 */
/**
 * What the trigger shows: the label (none, all, vertical Z or the count),
 * whether there is anything to choose from, and the tooltip. The toolbar's
 * overflow `⋯` reads it for its entry.
 */
export function useChannelPresetSummary(): {
  label: string
  disabled: boolean
  title: string
} {
  const { t } = useLocale()
  const stations = useSessionSelector((state) => state.stations)
  const rows = useWorkspace((state) => state.rows)
  const allChannels = useMemo(() => allChannelsOf(stations), [stations])
  const allVerticals = useMemo(() => allVerticalsOf(stations), [stations])
  const disabled = allChannels.length === 0 && rows.length === 0
  const label =
    rows.length === 0
      ? t("wave.channels_none")
      : allChannels.length > 0 && sameChannelSet(rows, allChannels)
        ? t("wave.all_channels")
        : allVerticals.length > 0 && sameChannelSet(rows, allVerticals)
          ? t("wave.all_channels_only_z")
          : fill(t("wave.channels_shown"), { n: String(rows.length) })
  return {
    label,
    disabled,
    title: disabled
      ? t("wave.all_channels_empty")
      : t("wave.channel_presets_tip"),
  }
}

export function ChannelPresetMenu({
  variant = "outline",
  align = "end",
  testId,
  anchor,
  onClose,
}: {
  variant?: "outline" | "ghost"
  align?: "start" | "end"
  testId?: string
  /**
   * Opens the popover at this element instead of a trigger of its own: the
   * toolbar's overflow `⋯` mounts it this way once its entry is chosen.
   */
  anchor?: RefObject<HTMLElement | null>
  /** Called when the anchored popover closes. */
  onClose?: () => void
}) {
  const { t } = useLocale()
  const store = useWorkspaceStore()
  const stations = useSessionSelector((state) => state.stations)
  const rows = useWorkspace((state) => state.rows)
  const summary = useChannelPresetSummary()

  const allChannels = useMemo(() => allChannelsOf(stations), [stations])
  const allVerticals = useMemo(() => allVerticalsOf(stations), [stations])
  const stationsWithChannelsCount = useMemo(
    () => stations.filter((st) => channelsOf(st).length > 0).length,
    [stations]
  )
  const shownStations = useMemo(
    () => shownStationsOf(rows, stations),
    [rows, stations]
  )
  const canUseShownScope =
    shownStations.length > 0 && shownStations.length < stationsWithChannelsCount

  const sensors = useMemo(() => availableSensorsOf(stations), [stations])
  const bands = useMemo(() => availableBandsOf(stations), [stations])

  const isAll = allChannels.length > 0 && sameChannelSet(rows, allChannels)
  const isVerticals =
    allVerticals.length > 0 && sameChannelSet(rows, allVerticals)
  const isEmpty = rows.length === 0

  /** The choice the popover opens with: the one the rows show, if any. */
  function openingChoice(
    current: { scope: "all" | "shown"; spec: ChannelFilterSpec } = {
      scope: "all",
      spec: DEFAULT_CHANNEL_FILTER,
    }
  ): { scope: "all" | "shown"; spec: ChannelFilterSpec } {
    if (isAll) {
      return { scope: "all", spec: DEFAULT_CHANNEL_FILTER }
    }
    if (isVerticals) {
      return {
        scope: "all",
        spec: { ...DEFAULT_CHANNEL_FILTER, component: "z", primaryOnly: true },
      }
    }
    if (!canUseShownScope) {
      return { ...current, scope: "all" }
    }
    return current
  }

  // Anchored, the popover is mounted open and starts from the rows' choice.
  const [open, setOpen] = useState(anchor !== undefined)
  const [scope, setScope] = useState<"all" | "shown">(() =>
    anchor !== undefined ? openingChoice().scope : "all"
  )
  const [spec, setSpec] = useState<ChannelFilterSpec>(() =>
    anchor !== undefined ? openingChoice().spec : DEFAULT_CHANNEL_FILTER
  )
  const effectiveScope = scope === "shown" && canUseShownScope ? "shown" : "all"
  const activeStations = effectiveScope === "shown" ? shownStations : stations

  function applySpec(
    nextSpec: ChannelFilterSpec,
    nextScope: "all" | "shown" = effectiveScope
  ) {
    setSpec(nextSpec)
    setScope(nextScope)
    const targetStations =
      nextScope === "shown" && canUseShownScope ? shownStations : stations
    const next = selectChannels(targetStations, nextSpec)
    store.update((state) => replaceRows(state, next))
  }

  function applyClear() {
    store.update((state) => replaceRows(state, []))
  }

  function handleOpenChange(nextOpen: boolean) {
    if (nextOpen) {
      // Sync initial visual selection to match the current displayed rows when possible.
      const choice = openingChoice({ scope, spec })
      setScope(choice.scope)
      setSpec(choice.spec)
    }
    setOpen(nextOpen)
    if (!nextOpen) {
      onClose?.()
    }
  }

  const isFilterSynced =
    !isEmpty && sameChannelSet(rows, selectChannels(activeStations, spec))

  return (
    <Popover.Root open={open} onOpenChange={handleOpenChange}>
      {anchor ? null : (
        <Popover.Trigger
          render={
            <Button
              type="button"
              data-ui="control"
              data-channel-presets={testId ?? "true"}
              size="xs"
              variant={variant}
              disabled={summary.disabled}
              title={summary.title}
              className="shrink-0 gap-1"
            />
          }
        >
          <span>{summary.label}</span>
          <ChevronDownIcon className="size-3 text-muted-foreground" />
        </Popover.Trigger>
      )}
      <Popover.Portal>
        <Popover.Positioner
          anchor={anchor}
          align={align}
          sideOffset={4}
          className="z-50 outline-none"
        >
          <Popover.Popup
            data-channel-presets-menu
            finalFocus={anchor}
            className="w-72 rounded-[4px] border border-border bg-panel p-2.5 text-ui-sm text-foreground shadow-xl outline-none"
          >
            <div className="flex flex-col gap-2.5">
              {canUseShownScope ? (
                <FilterRow
                  label={t("wave.preset_group_scope")}
                  value={isFilterSynced ? `scope-${effectiveScope}` : null}
                >
                  <Pill
                    dataId="scope-all"
                    label={t("wave.presets_all_stations")}
                    count={stationsWithChannelsCount}
                    onClick={() => applySpec(spec, "all")}
                  />
                  <Pill
                    dataId="scope-shown"
                    label={t("wave.preset_scope_shown")}
                    count={shownStations.length}
                    onClick={() => applySpec(spec, "shown")}
                  />
                </FilterRow>
              ) : null}

              <FilterRow
                label={t("wave.preset_group_component")}
                value={isFilterSynced ? `comp-${spec.component}` : null}
              >
                {(
                  [
                    ["all", t("wave.preset_opt_all")],
                    ["z", t("wave.preset_opt_z")],
                    ["horizontal", t("wave.preset_opt_horizontal")],
                  ] as [ChannelComponentFilter, string][]
                ).map(([value, label]) => {
                  const nextSpec = { ...spec, component: value }
                  const count = selectChannels(activeStations, nextSpec).length
                  return (
                    <Pill
                      key={value}
                      dataId={`comp-${value}`}
                      disabled={count === 0}
                      label={label}
                      count={count}
                      onClick={() => applySpec(nextSpec)}
                    />
                  )
                })}
              </FilterRow>

              {sensors.length > 0 ? (
                <FilterRow
                  label={t("wave.preset_group_sensor")}
                  value={isFilterSynced ? `sensor-${spec.sensor}` : null}
                >
                  {(
                    [
                      ["all", t("wave.preset_opt_all")],
                      ...(sensors.includes("velocity")
                        ? ([
                            ["velocity", t("wave.preset_opt_velocity")],
                          ] as const)
                        : []),
                      ...(sensors.includes("accel")
                        ? ([["accel", t("wave.preset_opt_accel")]] as const)
                        : []),
                    ] as [ChannelSensorFilter, string][]
                  ).map(([value, label]) => {
                    const nextSpec = { ...spec, sensor: value }
                    const count = selectChannels(
                      activeStations,
                      nextSpec
                    ).length
                    return (
                      <Pill
                        key={value}
                        dataId={`sensor-${value}`}
                        disabled={count === 0}
                        label={label}
                        count={count}
                        onClick={() => applySpec(nextSpec)}
                      />
                    )
                  })}
                </FilterRow>
              ) : null}

              {bands.length > 1 ? (
                <FilterRow
                  label={t("wave.preset_group_band")}
                  value={isFilterSynced ? `band-${spec.band}` : null}
                >
                  {(
                    [
                      ["all", t("wave.preset_opt_all")],
                      ...(bands.includes("broadband")
                        ? ([
                            ["broadband", t("wave.preset_opt_band_b")],
                          ] as const)
                        : []),
                      ...(bands.includes("high")
                        ? ([["high", t("wave.preset_opt_band_h")]] as const)
                        : []),
                      ...(bands.includes("short")
                        ? ([["short", t("wave.preset_opt_band_s")]] as const)
                        : []),
                    ] as [ChannelBandFilter, string][]
                  ).map(([value, label]) => {
                    const nextSpec = { ...spec, band: value }
                    const count = selectChannels(
                      activeStations,
                      nextSpec
                    ).length
                    return (
                      <Pill
                        key={value}
                        dataId={`band-${value}`}
                        disabled={count === 0}
                        label={label}
                        count={count}
                        onClick={() => applySpec(nextSpec)}
                      />
                    )
                  })}
                </FilterRow>
              ) : null}

              <FilterRow
                label={t("wave.preset_group_instrument")}
                value={
                  isFilterSynced
                    ? spec.primaryOnly
                      ? "inst-primary"
                      : "inst-all"
                    : null
                }
              >
                {(
                  [
                    [false, t("wave.preset_opt_all_instruments")],
                    [true, t("wave.preset_opt_primary_only")],
                  ] as [boolean, string][]
                ).map(([value, label]) => {
                  const nextSpec = { ...spec, primaryOnly: value }
                  const count = selectChannels(activeStations, nextSpec).length
                  return (
                    <Pill
                      key={String(value)}
                      dataId={value ? "inst-primary" : "inst-all"}
                      disabled={count === 0}
                      label={label}
                      count={count}
                      onClick={() => applySpec(nextSpec)}
                    />
                  )
                })}
              </FilterRow>

              <div className="flex items-center justify-between gap-2 border-t border-border/70 pt-2">
                <span className="font-mono text-micro text-muted-foreground">
                  {fill(t("wave.preset_shown_of_total"), {
                    shown: String(rows.length),
                    total: String(allChannels.length),
                  })}
                </span>
                <div className="flex items-center gap-1">
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    data-channel-preset="all"
                    disabled={allChannels.length === 0 || isAll}
                    className="h-[calc(var(--control-h)+2px)] px-2 text-ui-sm"
                    onClick={() => applySpec(DEFAULT_CHANNEL_FILTER, "all")}
                  >
                    {t("wave.all_channels")}
                  </Button>
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    data-channel-preset="clear"
                    disabled={isEmpty}
                    className="h-[calc(var(--control-h)+2px)] gap-1 px-2 text-ui-sm text-danger hover:bg-danger/15 hover:text-danger"
                    onClick={applyClear}
                  >
                    <Trash2Icon className="size-3" />
                    {t("wave.preset_clear_short")}
                  </Button>
                </div>
              </div>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

/** One choice of the filter: `value` is the pressed pill's `dataId`. */
function FilterRow({
  label,
  value,
  children,
}: {
  label: string
  value: string | null
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-col gap-1">
      <div className="text-micro font-medium tracking-wide text-muted-foreground">
        {label}
      </div>
      <Segmented
        aria-label={label}
        value={value}
        className="flex flex-wrap gap-1"
      >
        {children}
      </Segmented>
    </div>
  )
}

/** One option of a `FilterRow`, pressed when it is the row's value. */
function Pill({
  dataId,
  label,
  count,
  disabled = false,
  onClick,
}: {
  dataId: string
  label: string
  count: number
  disabled?: boolean
  onClick: () => void
}) {
  return (
    <SegmentedItem
      value={dataId}
      plain
      data-ui="control"
      data-channel-preset={dataId}
      disabled={disabled}
      className={(pressed) =>
        cn(
          "group inline-flex h-[calc(var(--control-h)+2px)] items-center gap-1 rounded-[3px] border px-2 text-ui-sm transition-colors",
          pressed
            ? "border-accent bg-accent/15 font-medium text-accent"
            : "border-border bg-background/60 text-foreground hover:bg-raised",
          disabled && "cursor-not-allowed opacity-40 hover:bg-background/60"
        )
      }
      onClick={onClick}
    >
      <span>{label}</span>
      <span className="font-mono text-micro text-muted-foreground group-data-pressed:text-accent/80">
        {count}
      </span>
    </SegmentedItem>
  )
}

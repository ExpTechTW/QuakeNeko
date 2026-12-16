import { useState } from "react"
import { Menu } from "@base-ui/react/menu"
import { ChevronDownIcon, ChevronRightIcon } from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type { WaveFilter } from "@/engine/client.ts"
import {
  DEFAULT_FILTER_ORDER,
  FILTER_ORDER_PRESETS,
  FILTER_PRESETS,
  filterLabel,
  MAX_FILTER_ORDER,
  MIN_FILTER_ORDER,
} from "@/state/filters.ts"
import { useLocale } from "@/state/provider.tsx"
import { sameFilter } from "@/state/workspace.ts"
import { cn } from "cn"
import {
  customFilter,
  filterFormState,
  isPreset,
  type CustomFilterError,
  type CustomFilterKind,
} from "./filter.ts"
import { CHECK, ITEM, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"

const FILTER_ERRORS: Record<CustomFilterError, string> = {
  empty: "wave.filter_empty",
  number: "wave.filter_bad_number",
  order: "wave.filter_bad_order",
  filter_order: "wave.filter_bad_filter_order",
}

/** The radio value of the 自訂… item; the presets' values are the presets. */
const CUSTOM = "custom"

const FILTER_KINDS: { id: CustomFilterKind; label: string }[] = [
  { id: "highpass", label: "wave.filter_type_highpass" },
  { id: "lowpass", label: "wave.filter_type_lowpass" },
  { id: "bandpass", label: "wave.filter_type_bandpass" },
]

interface FilterMenuProps {
  filter: WaveFilter
  onFilter: (filter: WaveFilter) => void
  /** True on historical/static windows where zero-phase (forward–backward) filtering is valid. */
  allowZeroPhase?: boolean
}

/**
 * The filter menu's state: open or not, and the custom form, which is set
 * from the active filter each time the menu opens.
 */
function useFilterMenu({
  filter,
  onFilter,
  allowZeroPhase = false,
}: FilterMenuProps) {
  const [open, setOpen] = useState(false)
  const [custom, setCustom] = useState(false)
  const [kind, setKind] = useState<CustomFilterKind>("bandpass")
  const [low, setLow] = useState("1")
  const [high, setHigh] = useState("10")
  const [order, setOrder] = useState(String(DEFAULT_FILTER_ORDER))
  const [zeroPhase, setZeroPhase] = useState(false)
  const [error, setError] = useState<CustomFilterError | null>(null)
  const preset = isPreset(filter)

  function onOpenChange(next: boolean) {
    setOpen(next)
    if (next) {
      const form = filterFormState(filter)
      setKind(form.kind)
      setLow(form.low)
      setHigh(form.high)
      setOrder(form.order)
      setZeroPhase(allowZeroPhase && form.zeroPhase)
      setCustom(!preset)
      setError(null)
    }
  }

  /** Applies the custom form; true when it was valid. */
  function apply(): boolean {
    const result = customFilter(low, high, {
      kind,
      orderText: order,
      zeroPhase: allowZeroPhase && zeroPhase,
    })
    if ("error" in result) {
      setError(result.error)
      return false
    }
    onFilter(result.filter)
    setOpen(false)
    return true
  }

  return {
    filter,
    onFilter,
    allowZeroPhase,
    open,
    onOpenChange,
    custom,
    setCustom,
    kind,
    setKind,
    low,
    setLow,
    high,
    setHigh,
    order,
    setOrder,
    zeroPhase,
    setZeroPhase,
    error,
    setError,
    apply,
  }
}

type FilterMenuState = ReturnType<typeof useFilterMenu>

/** The active filter's label; a two-way filter reads one-way where two-way is off. */
function useFilterLabel(filter: WaveFilter, allowZeroPhase: boolean): string {
  const { t } = useLocale()
  const effectiveFilter: WaveFilter =
    !allowZeroPhase && filter.kind !== "none" && filter.zero_phase
      ? { ...filter, zero_phase: false }
      : filter
  return filterLabel(effectiveFilter, t)
}

/**
 * Filter menu with presets and a full custom Butterworth form:
 * High-pass / Low-pass / Band-pass, configurable order (1–20), and
 * causal (one-way) vs zero-phase (two-way, enabled only in static/historical views).
 */
export function FilterControl({
  filter,
  onFilter,
  scope = "wave",
  allowZeroPhase = false,
}: FilterMenuProps & {
  scope?: "wave" | "heli"
}) {
  const { t } = useLocale()
  const wave = scope === "wave"
  const menu = useFilterMenu({ filter, onFilter, allowZeroPhase })
  const label = useFilterLabel(filter, allowZeroPhase)

  return (
    <Menu.Root open={menu.open} onOpenChange={menu.onOpenChange}>
      <Menu.Trigger
        data-ui="control"
        data-filter-trigger={wave ? "" : undefined}
        data-heli-filter={wave ? undefined : ""}
        title={`${label} · ${t(wave ? "wave.filter" : "heli.filter")}`}
        className={cn(
          buttonVariants({ variant: "ghost", size: "xs" }),
          "max-w-[220px] shrink-0",
          filter.kind === "none"
            ? null
            : "border border-accent/35 bg-accent/10 text-accent hover:bg-accent/15"
        )}
      >
        <span className="min-w-0 truncate">{label}</span>
        <ChevronDownIcon className="text-muted-foreground" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner align="start" sideOffset={2} className={POSITIONER}>
          <Menu.Popup
            aria-label={t("wave.filter")}
            className={cn(POPUP, menu.custom ? "w-68" : "w-56")}
            data-filter-menu={wave ? "" : undefined}
            data-heli-filter-menu={wave ? undefined : ""}
          >
            <FilterMenuBody menu={menu} wave={wave} />
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

/**
 * The filter menu's items: the presets and 自訂…, a radio group whose checked
 * item is the active filter, then the custom form while it is open. Shared by
 * the toolbar's menu and the overflow `⋯`'s submenu.
 */
function FilterMenuBody({
  menu,
  wave,
  onApplied,
}: {
  menu: FilterMenuState
  wave: boolean
  /** Called once the custom form applied a filter. */
  onApplied?: () => void
}) {
  const { t } = useLocale()
  const {
    filter,
    onFilter,
    allowZeroPhase,
    custom,
    setCustom,
    kind,
    setKind,
    low,
    setLow,
    high,
    setHigh,
    order,
    setOrder,
    zeroPhase,
    setZeroPhase,
    error,
    setError,
    apply,
  } = menu
  const parsedOrder = Number(order.trim())
  const orderPreset = FILTER_ORDER_PRESETS.find((n) => n === parsedOrder)
  const checked = FILTER_PRESETS.find((item) => sameFilter(item, filter))

  return (
    <>
      <Menu.RadioGroup value={checked ?? CUSTOM}>
        {FILTER_PRESETS.map((item) => {
          const itemLabel = filterLabel(item, t)
          return (
            <Menu.RadioItem
              key={itemLabel}
              value={item}
              label={itemLabel}
              closeOnClick
              data-filter={wave ? itemLabel : undefined}
              data-heli-filter-item={wave ? undefined : itemLabel}
              className={ITEM}
              onClick={() => onFilter(item)}
            >
              <span className={CHECK}>
                <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
              </span>
              {itemLabel}
            </Menu.RadioItem>
          )
        })}
        <Menu.Separator className={SEPARATOR} />
        {/* Opens the form below; only 套用 changes the filter. */}
        <Menu.RadioItem
          value={CUSTOM}
          label={t("wave.filter_custom")}
          aria-expanded={custom}
          data-filter-custom
          className={ITEM}
          onClick={() => setCustom((value) => !value)}
        >
          <span className={CHECK}>
            <Menu.RadioItemIndicator>✓</Menu.RadioItemIndicator>
          </span>
          {t("wave.filter_custom")}
        </Menu.RadioItem>
      </Menu.RadioGroup>
      {custom ? (
        <form
          data-filter-form
          className="flex flex-col gap-2 px-2 pt-1.5 pb-2"
          onSubmit={(submit) => {
            submit.preventDefault()
            if (apply()) {
              onApplied?.()
            }
          }}
          onKeyDown={(key) => {
            // Keys typed in the form stay in it: the menu would take
            // them for item navigation and typeahead. Esc still
            // closes the menu and Tab still moves focus.
            if (key.key !== "Escape" && key.key !== "Tab") {
              key.stopPropagation()
            }
          }}
        >
          <div className="flex flex-col gap-1">
            <span className="text-micro font-medium text-muted-foreground">
              {t("wave.filter_type")}
            </span>
            <Segmented<CustomFilterKind>
              aria-label={t("wave.filter_type")}
              value={kind}
              className="grid grid-cols-3 gap-0.5 rounded-[3px] border bg-background/60 p-0.5"
            >
              {FILTER_KINDS.map((item) => (
                <SegmentedItem
                  key={item.id}
                  value={item.id}
                  plain
                  data-ui="control"
                  data-filter-type={item.id}
                  onClick={() => {
                    setKind(item.id)
                    setError(null)
                  }}
                  className={(pressed) =>
                    cn(
                      "h-[calc(var(--control-h)-2px)] rounded-[2px] text-ui-sm font-medium transition-colors",
                      pressed
                        ? "bg-secondary text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )
                  }
                >
                  {t(item.label)}
                </SegmentedItem>
              ))}
            </Segmented>
          </div>

          <div className="flex items-end gap-1.5">
            {kind !== "lowpass" ? (
              <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-micro text-muted-foreground">
                {t("wave.filter_low")}
                <Input
                  data-filter-low
                  inputMode="decimal"
                  autoFocus
                  className="h-[calc(var(--control-h)+2px)] font-mono text-ui-sm"
                  value={low}
                  onChange={(change) => {
                    setLow(change.currentTarget.value)
                    setError(null)
                  }}
                />
              </label>
            ) : null}
            {kind === "bandpass" ? (
              <span className="pb-1 text-dim">–</span>
            ) : null}
            {kind !== "highpass" ? (
              <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-micro text-muted-foreground">
                {t("wave.filter_high")}
                <Input
                  data-filter-high
                  inputMode="decimal"
                  autoFocus={kind === "lowpass"}
                  className="h-[calc(var(--control-h)+2px)] font-mono text-ui-sm"
                  value={high}
                  onChange={(change) => {
                    setHigh(change.currentTarget.value)
                    setError(null)
                  }}
                />
              </label>
            ) : null}
          </div>

          <div className="flex flex-col gap-1">
            <span className="text-micro font-medium text-muted-foreground">
              {t("wave.filter_order")}
            </span>
            <div className="flex items-center gap-1">
              <Segmented
                value={orderPreset === undefined ? null : String(orderPreset)}
                className="flex flex-1 gap-0.5"
              >
                {FILTER_ORDER_PRESETS.map((n) => (
                  <SegmentedItem
                    key={n}
                    value={String(n)}
                    data-ui="control"
                    data-filter-order-preset={n}
                    className="h-[calc(var(--control-h)+2px)] flex-1 px-1 font-mono text-ui-sm"
                    onClick={() => {
                      setOrder(String(n))
                      setError(null)
                    }}
                  >
                    {n}
                  </SegmentedItem>
                ))}
              </Segmented>
              <Input
                type="number"
                data-filter-order
                aria-label={t("wave.filter_order")}
                min={MIN_FILTER_ORDER}
                max={MAX_FILTER_ORDER}
                step={1}
                className="h-[calc(var(--control-h)+2px)] w-14 px-1.5 text-right font-mono text-ui-sm"
                value={order}
                onChange={(change) => {
                  setOrder(change.currentTarget.value)
                  setError(null)
                }}
              />
            </div>
          </div>

          <div className="flex flex-col gap-1">
            <span className="text-micro font-medium text-muted-foreground">
              {t("wave.filter_direction")}
            </span>
            <Segmented
              aria-label={t("wave.filter_direction")}
              value={allowZeroPhase && zeroPhase ? "zero_phase" : "causal"}
              className="grid grid-cols-2 gap-0.5 rounded-[3px] border bg-background/60 p-0.5"
            >
              <SegmentedItem
                value="causal"
                plain
                data-ui="control"
                data-filter-direction="causal"
                onClick={() => setZeroPhase(false)}
                className={(pressed) =>
                  cn(
                    "h-[calc(var(--control-h)-2px)] rounded-[2px] text-ui-sm font-medium transition-colors",
                    pressed
                      ? "bg-secondary text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground"
                  )
                }
              >
                {t("wave.filter_causal")}
              </SegmentedItem>
              <SegmentedItem
                value="zero_phase"
                plain
                data-ui="control"
                data-filter-direction="zero_phase"
                disabled={!allowZeroPhase}
                title={
                  allowZeroPhase
                    ? t("wave.filter_zero_phase_tip")
                    : t("wave.filter_zero_phase_static_only")
                }
                onClick={() => {
                  if (allowZeroPhase) {
                    setZeroPhase(true)
                  }
                }}
                className={(pressed) =>
                  cn(
                    "h-[calc(var(--control-h)-2px)] rounded-[2px] text-ui-sm font-medium transition-colors",
                    !allowZeroPhase
                      ? "cursor-not-allowed text-dim opacity-55"
                      : pressed
                        ? "bg-secondary text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                  )
                }
              >
                {t("wave.filter_zero_phase")}
              </SegmentedItem>
            </Segmented>
            {!allowZeroPhase ? (
              <p className="text-micro text-muted-foreground">
                {t("wave.filter_zero_phase_static_only")}
              </p>
            ) : null}
          </div>

          {error ? (
            <p data-filter-error className="text-ui-sm text-danger">
              {t(FILTER_ERRORS[error])}
            </p>
          ) : null}
          <Button
            data-ui="control"
            type="submit"
            size="xs"
            className="self-end"
          >
            {t("wave.filter_apply")}
          </Button>
        </form>
      ) : null}
    </>
  )
}

/**
 * The wave filter as an entry of the toolbar's overflow `⋯`: a submenu with
 * the same items, state and selectors as the toolbar's filter menu. Its
 * trigger reads 濾波 and the active filter.
 */
export function FilterSubmenu({
  filter,
  onFilter,
  allowZeroPhase = false,
  onApplied,
}: FilterMenuProps & {
  /** Called once a custom filter was applied, to close the whole menu. */
  onApplied: () => void
}) {
  const { t } = useLocale()
  const menu = useFilterMenu({ filter, onFilter, allowZeroPhase })
  const label = useFilterLabel(filter, allowZeroPhase)
  return (
    <Menu.SubmenuRoot open={menu.open} onOpenChange={menu.onOpenChange}>
      <Menu.SubmenuTrigger
        data-filter-trigger=""
        title={`${label} · ${t("wave.filter")}`}
        className={cn(ITEM, "justify-between")}
      >
        <span>{t("wave.toolbar.filter")}</span>
        <span className="flex min-w-0 items-center gap-1">
          <span
            className={cn(
              "max-w-40 min-w-0 truncate",
              filter.kind === "none" ? "text-muted-foreground" : "text-accent"
            )}
          >
            {label}
          </span>
          <ChevronRightIcon className="size-3 shrink-0 text-muted-foreground" />
        </span>
      </Menu.SubmenuTrigger>
      <Menu.Portal>
        <Menu.Positioner className={POSITIONER} alignOffset={-4} sideOffset={2}>
          <Menu.Popup
            aria-label={t("wave.filter")}
            className={cn(POPUP, menu.custom ? "w-68" : "w-56")}
            data-filter-menu=""
          >
            <FilterMenuBody menu={menu} wave onApplied={onApplied} />
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.SubmenuRoot>
  )
}

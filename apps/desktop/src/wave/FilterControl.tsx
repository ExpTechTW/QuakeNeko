import { useState } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon } from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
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

const FILTER_KINDS: { id: CustomFilterKind; label: string }[] = [
  { id: "highpass", label: "wave.filter_type_highpass" },
  { id: "lowpass", label: "wave.filter_type_lowpass" },
  { id: "bandpass", label: "wave.filter_type_bandpass" },
]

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
}: {
  filter: WaveFilter
  onFilter: (filter: WaveFilter) => void
  scope?: "wave" | "heli"
  /** True on historical/static windows where zero-phase (forward–backward) filtering is valid. */
  allowZeroPhase?: boolean
}) {
  const { t } = useLocale()
  const wave = scope === "wave"
  const [open, setOpen] = useState(false)
  const [custom, setCustom] = useState(false)
  const [kind, setKind] = useState<CustomFilterKind>("bandpass")
  const [low, setLow] = useState("1")
  const [high, setHigh] = useState("10")
  const [order, setOrder] = useState(String(DEFAULT_FILTER_ORDER))
  const [zeroPhase, setZeroPhase] = useState(false)
  const [error, setError] = useState<CustomFilterError | null>(null)
  const preset = isPreset(filter)
  const effectiveFilter: WaveFilter =
    !allowZeroPhase && filter.kind !== "none" && filter.zero_phase
      ? { ...filter, zero_phase: false }
      : filter
  const label = filterLabel(effectiveFilter, t)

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

  function apply() {
    const result = customFilter(low, high, {
      kind,
      orderText: order,
      zeroPhase: allowZeroPhase && zeroPhase,
    })
    if ("error" in result) {
      setError(result.error)
      return
    }
    onFilter(result.filter)
    setOpen(false)
  }

  const parsedOrder = Number(order.trim())

  return (
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger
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
        <ChevronDownIcon className="text-dim" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner align="start" sideOffset={2} className={POSITIONER}>
          <Popover.Popup
            className={cn(POPUP, custom ? "w-68" : "w-56")}
            data-filter-menu={wave ? "" : undefined}
            data-heli-filter-menu={wave ? undefined : ""}
          >
            <div role="menu" aria-label={t("wave.filter")}>
              {FILTER_PRESETS.map((item) => {
                const checked = sameFilter(item, filter)
                const itemLabel = filterLabel(item, t)
                return (
                  <button
                    key={itemLabel}
                    type="button"
                    role="menuitemradio"
                    aria-checked={checked}
                    data-filter={wave ? itemLabel : undefined}
                    data-heli-filter-item={wave ? undefined : itemLabel}
                    className={ITEM}
                    onClick={() => {
                      onFilter(item)
                      setOpen(false)
                    }}
                  >
                    <span className={CHECK}>{checked ? "✓" : ""}</span>
                    {itemLabel}
                  </button>
                )
              })}
              <div className={SEPARATOR} />
              <button
                type="button"
                role="menuitemradio"
                aria-checked={!preset}
                aria-expanded={custom}
                data-filter-custom
                className={ITEM}
                onClick={() => setCustom((value) => !value)}
              >
                <span className={CHECK}>{preset ? "" : "✓"}</span>
                {t("wave.filter_custom")}
              </button>
              {custom ? (
                <form
                  data-filter-form
                  className="flex flex-col gap-2 px-2 pt-1.5 pb-2"
                  onSubmit={(submit) => {
                    submit.preventDefault()
                    apply()
                  }}
                >
                  <div className="flex flex-col gap-1">
                    <span className="text-[10px] font-medium text-muted-foreground">
                      {t("wave.filter_type")}
                    </span>
                    <div
                      role="group"
                      aria-label={t("wave.filter_type")}
                      className="grid grid-cols-3 gap-0.5 rounded-[3px] border bg-background/60 p-0.5"
                    >
                      {FILTER_KINDS.map((item) => {
                        const active = kind === item.id
                        return (
                          <button
                            key={item.id}
                            type="button"
                            data-ui="control"
                            data-filter-type={item.id}
                            aria-pressed={active}
                            onClick={() => {
                              setKind(item.id)
                              setError(null)
                            }}
                            className={cn(
                              "h-5 rounded-[2px] text-[11px] font-medium transition-colors",
                              active
                                ? "bg-secondary text-foreground shadow-xs"
                                : "text-muted-foreground hover:text-foreground"
                            )}
                          >
                            {t(item.label)}
                          </button>
                        )
                      })}
                    </div>
                  </div>

                  <div className="flex items-end gap-1.5">
                    {kind !== "lowpass" ? (
                      <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-[10px] text-muted-foreground">
                        {t("wave.filter_low")}
                        <Input
                          data-filter-low
                          inputMode="decimal"
                          autoFocus
                          className="h-6 font-mono text-[11px]"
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
                      <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-[10px] text-muted-foreground">
                        {t("wave.filter_high")}
                        <Input
                          data-filter-high
                          inputMode="decimal"
                          autoFocus={kind === "lowpass"}
                          className="h-6 font-mono text-[11px]"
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
                    <span className="text-[10px] font-medium text-muted-foreground">
                      {t("wave.filter_order")}
                    </span>
                    <div className="flex items-center gap-1">
                      <div className="flex flex-1 gap-0.5">
                        {FILTER_ORDER_PRESETS.map((n) => {
                          const active = parsedOrder === n
                          return (
                            <Button
                              key={n}
                              type="button"
                              data-ui="control"
                              data-filter-order-preset={n}
                              size="xs"
                              variant={active ? "secondary" : "ghost"}
                              aria-pressed={active}
                              className="h-6 flex-1 px-1 font-mono text-[11px]"
                              onClick={() => {
                                setOrder(String(n))
                                setError(null)
                              }}
                            >
                              {n}
                            </Button>
                          )
                        })}
                      </div>
                      <Input
                        type="number"
                        data-filter-order
                        aria-label={t("wave.filter_order")}
                        min={MIN_FILTER_ORDER}
                        max={MAX_FILTER_ORDER}
                        step={1}
                        className="h-6 w-14 px-1.5 text-right font-mono text-[11px]"
                        value={order}
                        onChange={(change) => {
                          setOrder(change.currentTarget.value)
                          setError(null)
                        }}
                      />
                    </div>
                  </div>

                  <div className="flex flex-col gap-1">
                    <span className="text-[10px] font-medium text-muted-foreground">
                      {t("wave.filter_direction")}
                    </span>
                    <div
                      role="group"
                      aria-label={t("wave.filter_direction")}
                      className="grid grid-cols-2 gap-0.5 rounded-[3px] border bg-background/60 p-0.5"
                    >
                      <button
                        type="button"
                        data-ui="control"
                        data-filter-direction="causal"
                        aria-pressed={!zeroPhase || !allowZeroPhase}
                        onClick={() => setZeroPhase(false)}
                        className={cn(
                          "h-5 rounded-[2px] text-[11px] font-medium transition-colors",
                          !zeroPhase || !allowZeroPhase
                            ? "bg-secondary text-foreground shadow-xs"
                            : "text-muted-foreground hover:text-foreground"
                        )}
                      >
                        {t("wave.filter_causal")}
                      </button>
                      <button
                        type="button"
                        data-ui="control"
                        data-filter-direction="zero_phase"
                        disabled={!allowZeroPhase}
                        aria-pressed={allowZeroPhase && zeroPhase}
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
                        className={cn(
                          "h-5 rounded-[2px] text-[11px] font-medium transition-colors",
                          !allowZeroPhase
                            ? "cursor-not-allowed text-dim opacity-55"
                            : zeroPhase
                              ? "bg-secondary text-foreground shadow-xs"
                              : "text-muted-foreground hover:text-foreground"
                        )}
                      >
                        {t("wave.filter_zero_phase")}
                      </button>
                    </div>
                    {!allowZeroPhase ? (
                      <p className="text-[10px] text-muted-foreground">
                        {t("wave.filter_zero_phase_static_only")}
                      </p>
                    ) : null}
                  </div>

                  {error ? (
                    <p data-filter-error className="text-[11px] text-danger">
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
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

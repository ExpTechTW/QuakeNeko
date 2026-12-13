import { useState } from "react"
import { Popover } from "@base-ui/react/popover"
import { ChevronDownIcon } from "lucide-react"

import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import type { WaveFilter } from "@/engine/client.ts"
import { FILTER_PRESETS, filterLabel } from "@/state/filters.ts"
import { useLocale } from "@/state/provider.tsx"
import { sameFilter } from "@/state/workspace.ts"
import { cn } from "cn"
import {
  customFilter,
  filterInputs,
  isPreset,
  type CustomFilterError,
} from "./filter.ts"
import { CHECK, ITEM, LABEL, POPUP, POSITIONER, SEPARATOR } from "./menu.ts"

const FILTER_ERRORS: Record<CustomFilterError, string> = {
  empty: "wave.filter_empty",
  number: "wave.filter_bad_number",
  order: "wave.filter_bad_order",
}

/**
 * Filter menu with check marks: the presets, then 自訂… with low and high
 * inputs. The button shows the active filter. A popover, not a menu, so the
 * inputs get their keys. The wave pane and the helicorder share it, each with
 * its own filter; `scope` only names the elements for tests. When the toolbar
 * is short of room the label truncates; the title keeps it whole.
 */
export function FilterControl({
  filter,
  onFilter,
  scope = "wave",
}: {
  filter: WaveFilter
  onFilter: (filter: WaveFilter) => void
  scope?: "wave" | "heli"
}) {
  const { t } = useLocale()
  const wave = scope === "wave"
  const [open, setOpen] = useState(false)
  const [custom, setCustom] = useState(false)
  const [low, setLow] = useState("")
  const [high, setHigh] = useState("")
  const [error, setError] = useState<CustomFilterError | null>(null)
  const preset = isPreset(filter)
  const label = filterLabel(filter, t)

  function onOpenChange(next: boolean) {
    setOpen(next)
    if (next) {
      const inputs = filterInputs(filter)
      setLow(inputs.low)
      setHigh(inputs.high)
      setCustom(!preset)
      setError(null)
    }
  }

  function apply() {
    const result = customFilter(low, high)
    if ("error" in result) {
      setError(result.error)
      return
    }
    onFilter(result.filter)
    setOpen(false)
  }

  return (
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger
        data-ui="control"
        data-filter-trigger={wave ? "" : undefined}
        data-heli-filter={wave ? undefined : ""}
        title={`${label} · ${t(wave ? "wave.filter" : "heli.filter")}`}
        className={cn(
          buttonVariants({ variant: "ghost", size: "xs" }),
          // The only control that gives way when a toolbar is short of room:
          // the label truncates and the title keeps it whole.
          "min-w-0 shrink",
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
            className={cn(POPUP, "w-56")}
            data-filter-menu={wave ? "" : undefined}
            data-heli-filter-menu={wave ? undefined : ""}
          >
            <div role="menu" aria-label={t("wave.filter")}>
              {FILTER_PRESETS.map((item) => {
                const checked = sameFilter(item, filter)
                const label = filterLabel(item, t)
                return (
                  <button
                    key={label}
                    type="button"
                    role="menuitemradio"
                    aria-checked={checked}
                    data-filter={wave ? label : undefined}
                    data-heli-filter-item={wave ? undefined : label}
                    className={ITEM}
                    onClick={() => {
                      onFilter(item)
                      setOpen(false)
                    }}
                  >
                    <span className={CHECK}>{checked ? "✓" : ""}</span>
                    {label}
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
                  className="flex flex-col gap-1.5 px-2 pt-1 pb-1.5"
                  onSubmit={(submit) => {
                    submit.preventDefault()
                    apply()
                  }}
                >
                  <div className="flex items-end gap-1.5">
                    <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-[11px] text-muted-foreground">
                      {t("wave.filter_low")}
                      <Input
                        data-filter-low
                        inputMode="decimal"
                        autoFocus
                        className="font-mono"
                        value={low}
                        onChange={(change) => {
                          setLow(change.currentTarget.value)
                          setError(null)
                        }}
                      />
                    </label>
                    <span className="pb-1 text-dim">–</span>
                    <label className="flex min-w-0 flex-1 flex-col gap-0.5 text-[11px] text-muted-foreground">
                      {t("wave.filter_high")}
                      <Input
                        data-filter-high
                        inputMode="decimal"
                        className="font-mono"
                        value={high}
                        onChange={(change) => {
                          setHigh(change.currentTarget.value)
                          setError(null)
                        }}
                      />
                    </label>
                  </div>
                  <p className={cn(LABEL, "px-0 py-0 whitespace-normal")}>
                    {t("wave.filter_hint")}
                  </p>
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

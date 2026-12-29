import { PlusIcon, XIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Input } from "@/components/ui/input.tsx"
import { OPEN_EDGES, TSUNAMI_DETAILS } from "@/engine/tsunami.ts"
import { cn } from "cn"
import {
  ChoiceField,
  FIELD_INPUT,
  FieldFrame,
  FlagField,
  FormPart,
  NumberField,
  type Form,
} from "./Field.tsx"
import { AREA_SIDES, type GaugeRow } from "./form.ts"
import { parameterLabel } from "./text.ts"

/** Four edges of a rectangle; blank ones show the rectangle that is used. */
function AreaField({ form, name }: { form: Form; name: "area" | "coast" }) {
  const { t } = form.text
  const texts = form.draft[name]
  const settled = form.settled.get(name)?.value
  const filled = AREA_SIDES.some((side) => texts[side] !== "")
  return (
    <FieldFrame
      form={form}
      name={name}
      label={`${parameterLabel(name, t)} (°)`}
      filled={filled}
      wide
    >
      <div className="grid grid-cols-4 gap-1">
        {AREA_SIDES.map((side) => (
          <label key={side} className="flex min-w-0 flex-col">
            <span className="text-micro text-muted-foreground">
              {t(`tsunami.side_${side}`)}
            </span>
            <Input
              type="text"
              inputMode="decimal"
              autoComplete="off"
              spellCheck={false}
              data-side={side}
              value={texts[side]}
              placeholder={
                settled?.type === "area"
                  ? settled.value[side].toFixed(1)
                  : undefined
              }
              className={cn(
                FIELD_INPUT,
                "px-1.5",
                texts[side] === "" && "border-dashed",
                filled && form.invalid.has(name) && "border-danger"
              )}
              onChange={(event) =>
                form.edit({
                  ...form.draft,
                  [name]: { ...texts, [side]: event.target.value },
                })
              }
            />
          </label>
        ))}
      </div>
    </FieldFrame>
  )
}

/** Places whose waveform is wanted besides the tide stations. */
function GaugeRows({ form, locked }: { form: Form; locked: boolean }) {
  const { t } = form.text
  const rows = form.draft.gauges
  const set = (next: GaugeRow[]) => form.edit({ ...form.draft, gauges: next })
  const texts = {
    name: t("tsunami.gauge_name"),
    lat: t("tsunami.gauge_lat"),
    lon: t("tsunami.gauge_lon"),
  }
  return (
    <FieldFrame
      form={form}
      name="gauges"
      label={parameterLabel("gauges", t)}
      filled={rows.length > 0}
      wide
    >
      {rows.map((row, i) => (
        <div
          key={i}
          data-gauge-row
          className="grid grid-cols-[1fr_4.5rem_4.5rem_var(--control-h)] gap-1"
        >
          {(["name", "lat", "lon"] as const).map((column) => (
            <Input
              key={column}
              value={row[column]}
              aria-label={texts[column]}
              placeholder={texts[column]}
              inputMode={column === "name" ? "text" : "decimal"}
              autoComplete="off"
              className={cn(
                column === "name" ? "text-ui-sm" : FIELD_INPUT,
                "px-1.5"
              )}
              onChange={(event) =>
                set(
                  rows.map((other, j) =>
                    i === j ? { ...other, [column]: event.target.value } : other
                  )
                )
              }
            />
          ))}
          {locked ? null : (
            <Button
              size="icon-xs"
              variant="ghost"
              aria-label={t("tsunami.gauge_remove")}
              title={t("tsunami.gauge_remove")}
              onClick={() => set(rows.filter((_, j) => i !== j))}
            >
              <XIcon />
            </Button>
          )}
        </div>
      ))}
      {locked ? null : (
        <Button
          size="xs"
          variant="outline"
          data-add-gauge
          className="self-start"
          onClick={() => set([...rows, { name: "", lat: "", lon: "" }])}
        >
          <PlusIcon />
          {t("tsunami.gauge_add")}
        </Button>
      )}
    </FieldFrame>
  )
}

/** 網格與計算: where, how fine, how long and with what constants. */
export function GridPart({ form, locked }: { form: Form; locked: boolean }) {
  const { t } = form.text
  return (
    <FormPart form={form} section="grid" title={t("tsunami.part_grid")}>
      <ChoiceField
        form={form}
        name="detail"
        options={TSUNAMI_DETAILS.map((value) => ({
          value,
          label: t(`tsunami.word_${value}`),
        }))}
      />
      <NumberField form={form} name="hours" />
      <AreaField form={form} name="area" />
      <AreaField form={form} name="coast" />
      <NumberField form={form} name="step_s" />
      <NumberField form={form} name="courant" />
      <NumberField form={form} name="manning" />
      <NumberField form={form} name="min_depth_m" />
      <FlagField form={form} name="coriolis" />
      <ChoiceField
        form={form}
        name="edge"
        options={OPEN_EDGES.map((value) => ({
          value,
          label: t(`tsunami.word_${value}`),
        }))}
      />
      <NumberField form={form} name="sea_level_m" />
      <NumberField form={form} name="arrival_m" />
      <GaugeRows form={form} locked={locked} />
    </FormPart>
  )
}

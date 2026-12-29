import { useId } from "react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { TimeField, useTimeField } from "@/components/TimeField.tsx"
import { Input } from "@/components/ui/input.tsx"
import { FormPart, Mark, NumberField, type Form } from "./Field.tsx"
import { parameterLabel, provenanceMark, provenanceReason } from "./text.ts"

/** 震源: when and where, how deep and how large. */
export function SourcePart({ form }: { form: Form }) {
  const { t } = form.text
  const nameId = useId()
  const { offsetSeconds } = useTimeZone()
  const { draft, edit } = form
  const time = useTimeField({
    value: draft.time?.value ?? null,
    offsetSeconds,
    // The simulation has no clock of its own: a time here is written out.
    now: () => Number.NaN,
    onCommit: (epoch) =>
      edit({ ...draft, time: { value: epoch, from: "user" } }),
  })
  const settledTime = form.settled.get("time")
  return (
    <FormPart form={form} section="source" title={t("tsunami.part_source")}>
      <div className="col-span-2 flex min-w-0 flex-col gap-0.5">
        <label htmlFor={nameId} className="text-micro text-muted-foreground">
          {parameterLabel("name", t)}
        </label>
        <Input
          id={nameId}
          data-tsunami-name
          value={draft.name.text}
          maxLength={120}
          autoComplete="off"
          placeholder={t("tsunami.name_hint")}
          className="text-ui-sm disabled:text-foreground disabled:opacity-100"
          onChange={({ target }) =>
            edit({ ...draft, name: { text: target.value, from: "user" } })
          }
        />
      </div>
      <div className="relative col-span-2" data-field="time">
        <TimeField field={time} label={parameterLabel("time", t)} />
        {settledTime !== undefined ? (
          <span className="absolute top-0 right-0 flex">
            <Mark
              {...provenanceMark(settledTime.provenance, t)}
              reason={provenanceReason(settledTime, t)}
            />
          </span>
        ) : null}
      </div>
      <NumberField form={form} name="lat" />
      <NumberField form={form} name="lon" />
      <NumberField form={form} name="depth_km" />
      <NumberField form={form} name="mw" />
    </FormPart>
  )
}

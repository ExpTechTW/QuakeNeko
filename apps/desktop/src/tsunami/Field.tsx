import { useId, type ReactNode } from "react"
import { TriangleAlertIcon } from "lucide-react"

import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Input } from "@/components/ui/input.tsx"
import type {
  Given,
  TsunamiCaution,
  TsunamiError,
  TsunamiParameter,
} from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { cn } from "cn"
import {
  withNumber,
  type Choices,
  type Draft,
  type InvalidField,
  type NumberKey,
} from "./form.ts"
import { CAUTION_SECTION, type FormSection } from "./keys.ts"
import {
  cautionText,
  errorText,
  flagText,
  parameterLabel,
  parameterValue,
  provenanceMark,
  provenanceReason,
  type ProvenanceMark,
  type TextContext,
} from "./text.ts"

/** What every part of the form reads and changes. */
export interface Form {
  draft: Draft
  edit: (draft: Draft) => void
  /** The settled values by name; empty until they are known. */
  settled: ReadonlyMap<string, TsunamiParameter>
  cautions: readonly TsunamiCaution[]
  error: TsunamiError | null
  invalid: ReadonlySet<InvalidField>
  text: TextContext
}

const UNITS: Partial<Record<NumberKey, string>> = {
  lat: "°",
  lon: "°",
  depth_km: "km",
  strike: "°",
  dip: "°",
  rake: "°",
  length_km: "km",
  width_km: "km",
  slip_m: "m",
  rigidity_gpa: "GPa",
  rise_s: "s",
  hours: "h",
  step_s: "s",
  manning: "s/m^⅓",
  min_depth_m: "m",
  sea_level_m: "m",
  arrival_m: "m",
}

/** Without these there is nothing to simulate. */
const REQUIRED: readonly string[] = ["lat", "lon", "mw"]

const MARK_CLASS: Record<ProvenanceMark["id"] | "required", string> = {
  entered: "text-foreground",
  event: "text-foreground",
  derived: "text-muted-foreground",
  default: "text-muted-foreground",
  assumed: "text-warn",
  missing: "text-muted-foreground",
  unused: "text-muted-foreground",
  required: "text-warn",
}

/** The small word that says where a value comes from, with why as its tip. */
export function Mark({
  id,
  label,
  reason,
}: {
  id: keyof typeof MARK_CLASS
  label: string
  reason?: string
}) {
  return (
    <span
      data-provenance={id}
      title={reason === "" ? undefined : reason}
      className={cn(
        "inline-flex shrink-0 items-center gap-0.5 text-micro",
        MARK_CLASS[id]
      )}
    >
      {id === "assumed" ? (
        <TriangleAlertIcon aria-hidden="true" className="size-2.5" />
      ) : null}
      {label}
    </span>
  )
}

/** The mark of a field: the settled value's, or the form's own before that. */
function FieldMark({
  form,
  name,
  filled,
}: {
  form: Form
  name: string
  filled: boolean
}) {
  const { t } = form.text
  const parameter = form.settled.get(name)
  if (parameter !== undefined) {
    return (
      <Mark
        {...provenanceMark(parameter.provenance, t)}
        reason={provenanceReason(parameter, t)}
      />
    )
  }
  if (filled) {
    return <Mark {...provenanceMark("entered", t)} />
  }
  return REQUIRED.includes(name) ? (
    <Mark id="required" label={t("tsunami.from_required")} />
  ) : null
}

function FieldError({ form, name }: { form: Form; name: string }) {
  const { error, invalid, text } = form
  const message = invalid.has(name as InvalidField)
    ? text.t("tsunami.not_a_number")
    : error?.what === name && error.key !== "missing"
      ? errorText(error, text.t)
      : null
  return message === null ? null : (
    <p role="alert" data-field-error={name} className="text-micro text-danger">
      {message}
    </p>
  )
}

/** A field's name with its unit, its mark, and what is wrong with it. */
export function FieldFrame({
  form,
  name,
  label,
  htmlFor,
  filled,
  wide = false,
  children,
}: {
  form: Form
  /** The value's name in the request. */
  name: string
  label: ReactNode
  htmlFor?: string
  filled: boolean
  /** Across both columns of the form. */
  wide?: boolean
  children: ReactNode
}) {
  const Label = htmlFor === undefined ? "span" : "label"
  return (
    <div
      data-field={name}
      className={cn("flex min-w-0 flex-col gap-0.5", wide && "col-span-2")}
    >
      {/* A name of two lines leaves the row's inputs side by side. */}
      <div className="flex min-w-0 flex-1 items-end justify-between gap-1">
        <Label
          htmlFor={htmlFor}
          className="min-w-0 text-micro text-balance [overflow-wrap:anywhere] break-keep text-muted-foreground"
        >
          {label}
        </Label>
        <FieldMark form={form} name={name} filled={filled} />
      </div>
      {children}
      <FieldError form={form} name={name} />
    </div>
  )
}

/** Blank fields have a dashed frame: what they show was not filled in. */
export const FIELD_INPUT =
  "font-mono text-ui-sm disabled:text-foreground disabled:opacity-100"

/** What a blank field will be, as its placeholder; empty when not known. */
function settledText(form: Form, name: string): string {
  const parameter = form.settled.get(name)
  return parameter === undefined || parameter.value.type === "none"
    ? ""
    : parameterValue(parameter, form.text)
}

export function NumberField({
  form,
  name,
  onText,
}: {
  form: Form
  name: NumberKey
  /** Takes the text instead of the form's own field. */
  onText?: (text: string) => void
}) {
  const id = useId()
  const { text } = form.draft.numbers[name]
  const unit = UNITS[name]
  const label = parameterLabel(name, form.text.t)
  const bad = form.invalid.has(name) || form.error?.what === name
  return (
    <FieldFrame
      form={form}
      name={name}
      htmlFor={id}
      label={
        unit === undefined ? (
          label
        ) : (
          <>
            {label} <span className="whitespace-nowrap">({unit})</span>
          </>
        )
      }
      filled={text !== ""}
    >
      <Input
        id={id}
        type="text"
        inputMode="decimal"
        autoComplete="off"
        spellCheck={false}
        value={text}
        placeholder={settledText(form, name)}
        aria-invalid={bad && text !== ""}
        className={cn(
          FIELD_INPUT,
          text === "" && "border-dashed",
          bad && text !== "" && "border-danger"
        )}
        onChange={(event) => {
          const next = event.target.value
          if (onText === undefined) {
            form.edit(withNumber(form.draft, name, next))
          } else {
            onText(next)
          }
        }}
      />
    </FieldFrame>
  )
}

/** A list whose first entry leaves the value to the engine and names it. */
export function ChoiceField<K extends keyof Choices>({
  form,
  name,
  options,
  wide,
}: {
  form: Form
  name: K
  options: readonly {
    value: NonNullable<Choices[K]>["value"]
    label: string
  }[]
  wide?: boolean
}) {
  const id = useId()
  const { t } = form.text
  const given: Given<unknown> = form.draft.choices[name]
  const auto = settledText(form, name)
  return (
    <FieldFrame
      form={form}
      name={name}
      htmlFor={id}
      label={parameterLabel(name, t)}
      filled={given !== null}
      wide={wide}
    >
      <select
        id={id}
        value={given === null ? "" : String(given.value)}
        className={cn(
          "h-(--control-h) w-full min-w-0 rounded-[3px] border border-input bg-background px-1.5 text-ui-sm text-foreground outline-none disabled:opacity-100",
          given === null && "border-dashed text-muted-foreground",
          FOCUS_RING
        )}
        onChange={(event) => {
          const picked = options.find(
            (option) => String(option.value) === event.target.value
          )
          form.edit({
            ...form.draft,
            choices: {
              ...form.draft.choices,
              [name]:
                picked === undefined
                  ? null
                  : { value: picked.value, from: "user" },
            },
          })
        }}
      >
        <option value="">
          {auto === ""
            ? t("tsunami.auto")
            : fill(t("tsunami.auto_value"), { value: auto })}
        </option>
        {options.map((option) => (
          <option key={String(option.value)} value={String(option.value)}>
            {option.label}
          </option>
        ))}
      </select>
    </FieldFrame>
  )
}

export function FlagField({
  form,
  name,
  wide,
}: {
  form: Form
  name: "horizontal" | "kajiura" | "coriolis"
  wide?: boolean
}) {
  const { t } = form.text
  return (
    <ChoiceField
      form={form}
      name={name}
      wide={wide}
      options={[true, false].map((value) => ({
        value,
        label: flagText(value, t),
      }))}
    />
  )
}

/** A line with the yellow triangle. */
export function CautionLine({ children }: { children: ReactNode }) {
  return (
    <li data-caution className="flex gap-1.5 text-ui-sm leading-snug">
      <TriangleAlertIcon
        aria-hidden="true"
        className="mt-[0.15em] size-3 shrink-0 text-warn"
      />
      <span>{children}</span>
    </li>
  )
}

/** A part of the form: its heading, its cautions, then two columns of fields. */
export function FormPart({
  form,
  section,
  title,
  aside,
  children,
}: {
  form: Form
  section: FormSection
  title: string
  aside?: ReactNode
  children: ReactNode
}) {
  // One the page does not know stands with the first part, as its key.
  const cautions = form.cautions.filter(
    ({ key }) =>
      ((CAUTION_SECTION as Record<string, FormSection>)[key] ?? "source") ===
      section
  )
  return (
    <section
      data-form-section={section}
      aria-label={title}
      className="border-b px-3 py-2.5"
    >
      <div className="mb-1.5 flex min-h-(--control-h) items-center justify-between gap-2">
        <h2 className="text-ui font-medium">{title}</h2>
        {aside}
      </div>
      {cautions.length > 0 ? (
        <ul className="mb-2 flex flex-col gap-1 rounded-[3px] border border-warn/40 bg-warn/10 px-2 py-1.5">
          {cautions.map((caution) => (
            <CautionLine key={caution.key}>
              {cautionText(caution, form.text.t)}
            </CautionLine>
          ))}
        </ul>
      ) : null}
      <div className="grid grid-cols-2 gap-x-2.5 gap-y-1.5">{children}</div>
    </section>
  )
}

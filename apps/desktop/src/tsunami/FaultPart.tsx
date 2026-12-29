import { useMemo, useState } from "react"
import { TableIcon, XIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import { FAULT_REFERENCES } from "@/engine/tsunami.ts"
import { Beachball } from "@/event/Beachball.tsx"
import { fill } from "@/i18n/index.ts"
import { FaultTableDialog } from "./FaultTableDialog.tsx"
import {
  ChoiceField,
  FlagField,
  FormPart,
  NumberField,
  type Form,
} from "./Field.tsx"
import { faultsMw } from "./faults.ts"
import {
  choosePlane,
  parseNumber,
  planeChoice,
  withAngle,
  type AngleKey,
  type Plane,
  type PlaneChoice,
} from "./form.ts"
import { auxiliaryPlane, doubleCouple } from "./geo.ts"
import { scalingName } from "./text.ts"
import { formatTick } from "@/lib/chartAxis.ts"

const ANGLES: readonly AngleKey[] = ["strike", "dip", "rake"]

/** The plane the fields show: what was typed, else what the engine takes. */
function shownPlane(form: Form): Plane | null {
  const angles = ANGLES.map((key) => {
    const typed = parseNumber(form.draft.numbers[key].text)
    const value = form.settled.get(key)?.value
    return typed ?? (value?.type === "number" ? value.value : null)
  })
  return angles.includes(null) ? null : (angles as unknown as Plane)
}

function planeText(plane: Plane): string {
  return plane.map((v) => formatTick(v, 0)).join("/")
}

/** The mechanism as a beachball, and which nodal plane is the fault. */
function Mechanism({ form }: { form: Form }) {
  const { t } = form.text
  const plane = shownPlane(form)
  const key = plane?.join(",") ?? ""
  const ball = useMemo(() => {
    if (key === "") {
      return null
    }
    const [strike, dip, rake] = key.split(",").map(Number) as [
      number,
      number,
      number,
    ]
    return {
      mt: doubleCouple(strike, dip, rake),
      plane1: { strike, dip, rake },
      plane2: auxiliaryPlane(strike, dip, rake),
    }
  }, [key])
  const { planes } = form.draft
  return (
    <div className="col-span-2 flex items-center gap-3">
      {ball === null ? null : (
        <Beachball
          {...ball}
          size={52}
          label={fill(t("eventpanel.beachball_label"), {
            strike: formatTick(ball.plane1.strike, 0),
            dip: formatTick(ball.plane1.dip, 0),
            rake: formatTick(ball.plane1.rake, 0),
          })}
        />
      )}
      {planes === null ? null : (
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="text-micro text-muted-foreground">
            {t("tsunami.plane_choice")}
          </span>
          <Segmented<PlaneChoice>
            aria-label={t("tsunami.plane_choice")}
            value={planeChoice(form.draft)}
            className="flex flex-wrap items-center gap-0.5"
          >
            {(["auto", "first", "second"] as const).map((choice) => (
              <SegmentedItem
                key={choice}
                value={choice}
                data-plane={choice}
                className="font-mono"
                onClick={() => form.edit(choosePlane(form.draft, choice))}
              >
                {choice === "auto"
                  ? t("tsunami.auto")
                  : planeText(planes[choice])}
              </SegmentedItem>
            ))}
          </Segmented>
        </div>
      )}
    </div>
  )
}

/** 斷層: one rectangle, or a table of several from a file of finite faults. */
export function FaultPart({
  form,
  locked,
}: {
  form: Form
  /** The form shows a run and cannot change. */
  locked: boolean
}) {
  const { t, catalog } = form.text
  const [tableOpen, setTableOpen] = useState(false)
  const { draft, edit } = form
  const { faults } = draft
  const table = (
    <Button
      size="xs"
      variant="outline"
      data-open-faults
      aria-haspopup="dialog"
      onClick={() => setTableOpen(true)}
    >
      <TableIcon />
      {t("tsunami.faults_open")}
    </Button>
  )
  const rigidity = form.settled.get("rigidity_gpa")?.value
  return (
    <FormPart
      form={form}
      section="fault"
      title={t("tsunami.part_fault")}
      aside={locked ? null : table}
    >
      {faults.length > 0 ? (
        <div
          data-fault-table
          className="col-span-2 flex items-center gap-2 rounded-[3px] border px-2 py-1.5 text-ui-sm"
        >
          <span className="min-w-0 flex-1">
            {fill(t("tsunami.faults_used"), {
              n: String(faults.length),
              mw: faultsMw(
                faults,
                rigidity?.type === "number" ? rigidity.value : 40
              ).toFixed(2),
            })}
          </span>
          {locked ? null : (
            <Button
              size="icon-xs"
              variant="ghost"
              data-clear-faults
              aria-label={t("tsunami.faults_clear")}
              title={t("tsunami.faults_clear")}
              onClick={() => edit({ ...draft, faults: [] })}
            >
              <XIcon />
            </Button>
          )}
        </div>
      ) : (
        <>
          <Mechanism form={form} />
          {ANGLES.map((name) => (
            <NumberField
              key={name}
              form={form}
              name={name}
              onText={(text) =>
                edit(withAngle(draft, name, text, shownPlane(form)))
              }
            />
          ))}
          <NumberField form={form} name="slip_m" />
          <NumberField form={form} name="length_km" />
          <NumberField form={form} name="width_km" />
          <NumberField form={form} name="rigidity_gpa" />
          <NumberField form={form} name="rise_s" />
          <ChoiceField
            form={form}
            name="reference"
            wide
            options={FAULT_REFERENCES.map((value) => ({
              value,
              label: t(`tsunami.word_${value}`),
            }))}
          />
          <ChoiceField
            form={form}
            name="scaling"
            wide
            options={(catalog?.scalings ?? []).map((scaling) => ({
              value: scaling.id,
              label: scalingName(scaling, t),
            }))}
          />
        </>
      )}
      <FlagField form={form} name="horizontal" wide />
      <FlagField form={form} name="kajiura" wide />
      {tableOpen ? (
        <FaultTableDialog
          faults={faults}
          onClose={() => setTableOpen(false)}
          onTake={(next) => {
            edit({ ...draft, faults: next })
            setTableOpen(false)
          }}
        />
      ) : null}
    </FormPart>
  )
}

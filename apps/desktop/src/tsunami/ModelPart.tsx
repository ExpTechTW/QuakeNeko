import { useId, type ReactNode } from "react"

import type { TsunamiModel, TsunamiModelId } from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { cn } from "cn"
import { FormPart, type Form } from "./Field.tsx"
import { countryName, methodText } from "./text.ts"

/** What a model can do, in the order of the list. */
const ABILITIES = ["inundation", "friction", "coriolis"] as const

function Row({
  group,
  value,
  checked,
  onPick,
  children,
}: {
  group: string
  value: string
  checked: boolean
  onPick: () => void
  children: ReactNode
}) {
  return (
    <label
      data-model={value}
      className={cn(
        "flex cursor-pointer items-start gap-2 px-2 py-1.5 hover:bg-raised has-focus-visible:outline-2 has-focus-visible:-outline-offset-2 has-focus-visible:outline-ring has-disabled:cursor-default",
        checked && "bg-raised"
      )}
    >
      <input
        type="radio"
        name={group}
        value={value}
        checked={checked}
        className="mt-0.5 size-3 shrink-0 accent-(--accent) outline-none"
        onChange={onPick}
      />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">{children}</span>
    </label>
  )
}

function ModelFacts({ model, form }: { model: TsunamiModel; form: Form }) {
  const { t, locale } = form.text
  return (
    <>
      <span className="text-micro text-muted-foreground">
        {model.countries.map((code) => countryName(code, locale)).join(" · ")}
        {" · "}
        {model.institute}
      </span>
      <span className="text-micro text-muted-foreground">
        {[
          t(`tsunami.word_${model.equations}`),
          ...ABILITIES.filter((ability) => model[ability]).map((ability) =>
            t(`tsunami.can_${ability}`)
          ),
        ].join(" · ")}
      </span>
    </>
  )
}

/** 模式: the eight models, and the one that is usual where the earthquake was. */
export function ModelPart({
  form,
  recommended,
  reason,
}: {
  form: Form
  recommended: TsunamiModelId | null
  /** Why it is recommended, a method's name. */
  reason: string
}) {
  const { t, catalog } = form.text
  const group = useId()
  const models = catalog?.models ?? []
  const given = form.draft.choices.model
  const pick = (model: TsunamiModelId | null) =>
    form.edit({
      ...form.draft,
      choices: {
        ...form.draft.choices,
        model: model === null ? null : { value: model, from: "user" },
      },
    })
  const named = models.find((model) => model.id === recommended)
  const chosen = models.find((model) => model.id === given?.value)
  return (
    <FormPart form={form} section="model" title={t("tsunami.part_model")}>
      <div
        role="radiogroup"
        aria-label={t("tsunami.part_model")}
        className="col-span-2 divide-y overflow-hidden rounded-[3px] border"
      >
        <Row
          group={group}
          value="auto"
          checked={given === null}
          onPick={() => pick(null)}
        >
          <span className="text-ui-sm">
            {named === undefined
              ? t("tsunami.auto")
              : fill(t("tsunami.auto_value"), { value: named.name })}
          </span>
          {named === undefined || reason === "" ? null : (
            <span
              data-recommended-reason
              className="text-micro text-muted-foreground"
            >
              {methodText(reason, t)}
            </span>
          )}
        </Row>
        {models.map((model) => (
          <Row
            key={model.id}
            group={group}
            value={model.id}
            checked={given?.value === model.id}
            onPick={() => pick(model.id)}
          >
            <span className="flex items-baseline justify-between gap-2">
              <span className="font-mono text-ui-sm">{model.name}</span>
              {model.id === recommended ? (
                <span
                  data-recommended
                  className="shrink-0 rounded-[2px] border border-foreground/40 px-1 text-micro"
                >
                  {t("tsunami.recommended")}
                </span>
              ) : null}
            </span>
            <ModelFacts model={model} form={form} />
          </Row>
        ))}
      </div>
      <p className="col-span-2 text-micro text-muted-foreground">
        {t("tsunami.model_note")}
        {chosen === undefined
          ? null
          : ` ${fill(t("tsunami.model_reference"), { reference: chosen.reference })}`}
      </p>
    </FormPart>
  )
}

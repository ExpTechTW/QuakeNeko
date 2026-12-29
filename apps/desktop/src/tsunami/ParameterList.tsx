import {
  PARAMETER_GROUPS,
  type TsunamiParameter,
  type TsunamiSetup,
} from "@/engine/tsunami.ts"
import { CautionLine, Mark } from "./Field.tsx"
import {
  cautionText,
  parameterLabel,
  parameterValue,
  provenanceMark,
  provenanceReason,
  type TextContext,
} from "./text.ts"

/** The parameters with the number of the grid each repeated one is about. */
export function numbered(
  parameters: readonly TsunamiParameter[]
): { parameter: TsunamiParameter; n: number }[] {
  const seen = new Map<string, number>()
  return parameters.map((parameter) => {
    const n = (seen.get(parameter.key) ?? 0) + 1
    seen.set(parameter.key, n)
    return { parameter, n }
  })
}

/**
 * 參數: every value of the run in the engine's order, with where it came from,
 * the same list as in the share picture.
 */
export function ParameterList({
  setup,
  text,
}: {
  setup: TsunamiSetup
  text: TextContext
}) {
  const { t } = text
  const rows = numbered(setup.parameters)
  return (
    <div data-tsunami-parameters className="flex flex-col gap-2 pb-3">
      {setup.cautions.length > 0 ? (
        <ul className="flex flex-col gap-1 border-b bg-warn/10 px-3 py-2">
          {setup.cautions.map((caution) => (
            <CautionLine key={caution.key}>
              {cautionText(caution, t)}
            </CautionLine>
          ))}
        </ul>
      ) : null}
      <p className="px-3 pt-1 text-micro text-muted-foreground">
        {t("tsunami.parameters_note")}
      </p>
      <table className="w-full table-fixed text-ui-sm">
        <colgroup>
          <col className="w-[32%]" />
          <col className="w-[30%]" />
          <col className="w-[11%]" />
          <col />
        </colgroup>
        <thead className="sr-only">
          <tr>
            <th scope="col">{t("tsunami.col_parameter")}</th>
            <th scope="col">{t("tsunami.col_value")}</th>
            <th scope="col">{t("tsunami.col_from")}</th>
            <th scope="col">{t("tsunami.col_reason")}</th>
          </tr>
        </thead>
        {PARAMETER_GROUPS.map((group) => {
          const own = rows.filter(({ parameter }) => parameter.group === group)
          return own.length === 0 ? null : (
            <tbody key={group}>
              <tr>
                <th
                  scope="rowgroup"
                  colSpan={4}
                  className="border-b px-3 pt-2 pb-1 text-left font-medium text-muted-foreground"
                >
                  {t(`tsunami.group_${group}`)}
                </th>
              </tr>
              {own.map(({ parameter, n }) => (
                <tr
                  key={`${parameter.key}${n}`}
                  data-parameter={parameter.key}
                  className="border-b border-border/60 align-baseline"
                >
                  <td className="py-0.5 pr-2 pl-3 text-muted-foreground">
                    {parameterLabel(parameter.key, t, n)}
                  </td>
                  <td className="py-0.5 pr-2 font-mono break-words">
                    {parameterValue(parameter, text)}
                    {parameter.unit === "" ||
                    parameter.value.type === "none" ? null : (
                      <span className="pl-1 text-muted-foreground">
                        {parameter.unit}
                      </span>
                    )}
                  </td>
                  <td className="py-0.5 pr-2">
                    <Mark {...provenanceMark(parameter.provenance, t)} />
                  </td>
                  <td className="py-0.5 pr-3 text-micro text-muted-foreground">
                    {provenanceReason(parameter, t)}
                  </td>
                </tr>
              ))}
            </tbody>
          )
        })}
      </table>
      <p data-tsunami-credits className="px-3 text-micro text-muted-foreground">
        {t("tsunami.credits")}
      </p>
    </div>
  )
}

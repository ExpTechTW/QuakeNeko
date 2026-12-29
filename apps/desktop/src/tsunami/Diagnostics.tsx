import type { DepthSource, TsunamiOutcome } from "@/engine/tsunami.ts"
import { fill } from "@/i18n/index.ts"
import { formatSignificant } from "@/lib/significant.ts"
import { useLocale } from "@/state/provider.tsx"
import { areaText, countText, durationText, powerText } from "./text.ts"

/** `30`, `7.5`: the width of a cell, arc-seconds. */
const arcSeconds = (perDegree: number) =>
  String(Number((3600 / perDegree).toFixed(2)))

/** The data a grid was made from; when finer data was wanted, that and why. */
function DepthData({ source }: { source: DepthSource }) {
  const { t } = useLocale()
  const { name, cells_per_degree: used, problem } = source
  if (used <= 0) {
    return <>{name || "\u2014"}</>
  }
  const wanted = source.wanted_cells_per_degree
  return (
    <>
      {`${name} · ${arcSeconds(used)}″`}
      {wanted > used ? (
        <span data-depth-coarser className="block text-micro text-warn">
          {fill(t("tsunami.diag_source_coarser"), {
            wanted: arcSeconds(wanted),
          })}
          {problem === null ? null : ` (${problem})`}
        </span>
      ) : null}
    </>
  )
}

/** 診斷: the figures that tell whether a run can be trusted, and its grids. */
export function Diagnostics({ outcome }: { outcome: TsunamiOutcome }) {
  const { t } = useLocale()
  const d = outcome.diagnostics
  const facts: { id: string; label: string; value: string; note?: string }[] = [
    {
      id: "courant",
      label: t("tsunami.diag_courant"),
      value: d.courant.toFixed(2),
      note: t("tsunami.diag_courant_note"),
    },
    {
      id: "displaced",
      label: t("tsunami.diag_displaced"),
      value: `${powerText(d.displaced_m3)} m³`,
    },
    {
      id: "energy",
      label: t("tsunami.diag_energy"),
      value: `${powerText(d.energy_j)} J`,
    },
    {
      id: "steps",
      label: t("tsunami.diag_steps"),
      value: fill(t("tsunami.diag_steps_value"), {
        n: countText(d.steps),
        step: formatSignificant(d.step_s, 3),
      }),
    },
    {
      id: "cells",
      label: t("tsunami.diag_cells"),
      value: countText(d.cells),
    },
    {
      id: "elapsed",
      label: t("tsunami.diag_elapsed"),
      value: durationText(d.elapsed_s, t),
    },
  ]
  return (
    <div data-tsunami-diagnostics className="flex flex-col gap-3 p-3">
      <dl className="grid grid-cols-[max-content_max-content_1fr] gap-x-4 gap-y-1 text-ui-sm">
        {facts.map(({ id, label, value, note }) => (
          <div key={id} data-diagnostic={id} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="font-mono">{value}</dd>
            <dd className="text-micro text-muted-foreground">{note}</dd>
          </div>
        ))}
      </dl>
      <table className="w-full text-ui-sm">
        <thead>
          <tr className="border-b text-left text-muted-foreground">
            <th scope="col" className="py-1 pr-3 font-medium">
              {t("tsunami.diag_grid")}
            </th>
            <th scope="col" className="py-1 pr-3 font-medium">
              {t("tsunami.diag_cell")}
            </th>
            <th scope="col" className="py-1 pr-3 font-medium">
              {t("tsunami.diag_size")}
            </th>
            <th scope="col" className="py-1 pr-3 font-medium">
              {t("tsunami.param_area")}
            </th>
            <th scope="col" className="py-1 font-medium">
              {t("tsunami.diag_source")}
            </th>
          </tr>
        </thead>
        <tbody className="font-mono">
          {outcome.grids.map((grid, i) => (
            <tr key={i} className="border-b">
              <td className="py-1 pr-3">{i + 1}</td>
              <td className="py-1 pr-3">
                {arcSeconds(grid.cells_per_degree)}″
              </td>
              <td className="py-1 pr-3">
                {grid.nx} × {grid.ny}
              </td>
              <td className="py-1 pr-3">{areaText(grid)}</td>
              <td className="py-1 font-sans">
                <DepthData source={grid.source} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

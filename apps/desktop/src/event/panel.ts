import type {
  EventCommand,
  EventView,
  MagnitudeBoundReason,
  MagnitudeDiagnosticView,
  MessageView,
  TimeWindow,
  VelocityModelView,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { clockLabel } from "@/lib/chartAxis.ts"
import { LOWER_BOUND, magnitudeLabel } from "@/monitor/format.ts"
import { toNslc, windowEdges } from "@/state/workspace.ts"
import {
  componentLetter,
  depthText,
  fixed,
  preferredMagnitude,
  stationCode,
  stationKey,
} from "./format.ts"

/**
 * Pure logic of the event panel (docs/DESIGN.md, "Event panel"). Nothing
 * here opens or folds a section: only the user does that.
 */

export type Section = "events" | "picks" | "locate" | "magnitude"

/** Where an engine message is shown: under a section, or under the header. */
export type MessagePlace = Section | "header"

export type Translate = (key: string) => string

const DASH = "—"
const BUSY = "event.busy"

/** The label of each region of the travel-time catalogue (`VelocityModelView.region`). */
const REGION_KEYS: Readonly<Record<string, string>> = {
  taiwan: "event.region_taiwan",
  japan: "event.region_japan",
  usa: "event.region_usa",
  italy: "event.region_italy",
  india: "event.region_india",
  global: "event.region_global",
  generic: "event.region_generic",
}

/** A region's name in the page's language, or the catalogue's word for one the page does not know. */
export function regionLabel(region: string, t: Translate): string {
  const key = REGION_KEYS[region]
  return key === undefined ? region : t(key)
}

/**
 * A catalogue model's name in the page's language (`velocity.model.<id>`),
 * or the engine's catalogue name for a model the page has no name for.
 */
export function modelName(
  model: Pick<VelocityModelView, "id" | "name">,
  t: Translate
): string {
  const key = `velocity.model.${model.id}`
  const text = t(key)
  return text === key ? model.name : text
}

/** One region's models in the model menu. */
export interface ChoiceGroup {
  label: string
  choices: { value: string; label: string }[]
}

/**
 * The model menu: the engine's catalogue models a locate can be asked for
 * (`locatable`; the global tables are tried beside every choice), under
 * their names in the page's language ([`modelName`]), grouped by region in
 * catalogue order — a region where its first model is — with the region's
 * name in the page's language.
 */
export function modelGroups(
  models: readonly VelocityModelView[],
  t: Translate
): ChoiceGroup[] {
  const groups = new Map<string, ChoiceGroup>()
  for (const model of models) {
    if (!model.locatable) {
      continue
    }
    let group = groups.get(model.region)
    if (group === undefined) {
      group = { label: regionLabel(model.region, t), choices: [] }
      groups.set(model.region, group)
    }
    group.choices.push({ value: model.id, label: modelName(model, t) })
  }
  return [...groups.values()]
}

/** The catalogue model with id `id`. */
export function velocityModel(
  models: readonly VelocityModelView[],
  id: string
): VelocityModelView | undefined {
  return models.find((model) => model.id === id)
}

/** Localized label for a pick method: `auto` is the automatic picker. */
export function formatPickMethod(method: string, t: Translate): string {
  const lower = method.trim().toLowerCase()
  if (lower === "auto") {
    return t("event.method_ai")
  }
  if (lower === "manual") {
    return t("event.method_manual")
  }
  return method
}

/**
 * Whether `model` (a catalogue id) is a 3-D model, whose travel-time tables
 * are built in the background.
 */
export function buildsTables(
  model: string,
  models: readonly VelocityModelView[]
): boolean {
  return velocityModel(models, model)?.kind === "grid3d"
}

/** Station terms exist only for the models that have them; the checkbox shows only for them. */
export function hasStationTerms(
  model: string,
  models: readonly VelocityModelView[]
): boolean {
  return velocityModel(models, model)?.station_terms === true
}

/** Appended to a model's name when station terms were applied (`qn_velocity::terms`). */
export const TERMS_SUFFIX = " + station terms"

/** The catalogue model an origin's `velocity_model` names (its name, with or without the terms suffix, or its id). */
export function originModel(
  velocityModelName: string,
  models: readonly VelocityModelView[]
): VelocityModelView | undefined {
  const name = velocityModelName.endsWith(TERMS_SUFFIX)
    ? velocityModelName.slice(0, -TERMS_SUFFIX.length)
    : velocityModelName
  return models.find((model) => model.name === name || model.id === name)
}

/**
 * The model an origin's `velocity_model` (or an engine note) names, in the
 * page's language ([`modelName`]), with station terms when the name has
 * them; the name itself when the catalogue does not know it.
 */
export function localModelName(
  velocityModelName: string,
  models: readonly VelocityModelView[],
  t: Translate
): string {
  const known = originModel(velocityModelName, models)
  if (known === undefined) {
    return velocityModelName
  }
  const name = modelName(known, t)
  return velocityModelName.endsWith(TERMS_SUFFIX)
    ? fill(t("event.model_with_terms"), { model: name })
    : name
}

/**
 * An origin's velocity model as the details show it: its name in the
 * page's language ([`localModelName`]) and the model's region
 * (`JMA2001 · Japan`), or the name alone when the catalogue does not know
 * it.
 */
export function modelLabel(
  velocityModelName: string,
  models: readonly VelocityModelView[],
  t: Translate
): string {
  const known = originModel(velocityModelName, models)
  if (known === undefined) {
    return velocityModelName
  }
  return fill(t("event.model_in_region"), {
    model: localModelName(velocityModelName, models, t),
    region: regionLabel(known.region, t),
  })
}

/** The section whose job is running. Only `pending` decides. */
export function runningSection(pending: string | null): Section | null {
  switch (pending) {
    case "loading":
    case "picking":
    case "far_picking":
    case "far_repicking":
      return "picks"
    case "locating":
    case "depth_phases":
      return "locate"
    default:
      return null
  }
}

export type ChipState = "empty" | "dirty" | "saved" | "clean"

/**
 * Header chip: `未儲存 ●` when there are unsaved edits, `已儲存 <file>` after a
 * save or open, `空白` without picks; `clean` is an unsaved event that has
 * picks but no edits (shown as `未儲存` without the dot).
 */
export function headerChip(
  event: Pick<EventView, "dirty" | "path" | "picks"> | null
): { state: ChipState; name: string | null } {
  if (event?.dirty) {
    return { state: "dirty", name: event.path }
  }
  if (event?.path) {
    return { state: "saved", name: event.path }
  }
  if (!event || event.picks.length === 0) {
    return { state: "empty", name: null }
  }
  return { state: "clean", name: null }
}

export function stationCount(picks: { nslc: string }[]): number {
  return new Set(picks.map((pick) => stationKey(pick.nslc))).size
}

/** `14 筆 · 8 站`. */
export function pickSummary(picks: { nslc: string }[], t: Translate): string {
  return fill(t("inspector.result_picks"), {
    picks: String(picks.length),
    stations: String(stationCount(picks)),
  })
}

/**
 * `23.95 N 121.60 E · 深 14.6 km · B` (`深 33 km（固定）` for a held depth),
 * or an em dash without an origin.
 */
export function originSummary(
  origin: Pick<
    NonNullable<EventView["origin"]>,
    "lat" | "lon" | "depth_km" | "depth_fixed" | "depth_source" | "quality"
  > | null,
  t: Translate
): string {
  if (!origin) {
    return DASH
  }
  const line = fill(t("inspector.result_origin"), {
    lat: fixed(origin.lat, 2),
    lon: fixed(origin.lon, 2),
    depth: depthText(
      origin.depth_km,
      origin.depth_fixed,
      origin.depth_source,
      1,
      t
    ),
  })
  return origin.quality === "" ? line : `${line} · ${origin.quality}`
}

/**
 * `ML 4.5` (the headline magnitude the engine marks; `Mw ≥6.6` for a lower
 * bound), or an em dash.
 */
export function magnitudeSummary(magnitudes: EventView["magnitudes"]): string {
  const chosen = preferredMagnitude(magnitudes)
  return chosen
    ? magnitudeLabel(chosen.value, chosen.mag_type, chosen.lower_bound === true)
    : DASH
}

type MagnitudeRow = EventView["magnitudes"][number]

/**
 * The scales calibrated on one region's data, the only ones ever out of
 * region: ML / ML* on Taiwan's, Mj on Japan's.
 */
const REGIONAL_TYPES: readonly string[] = ["ML", "ML*", "Mj"]

/** A lower bound's tooltip by why it is one. */
const BOUND_REASON_KEY: Record<MagnitudeBoundReason, string> = {
  spectral_saturation: "event.mag_bound_spectral_saturation",
  corner_below_band: "event.mag_bound_corner_below_band",
  stress_drop_implausible: "event.mag_bound_stress_drop_implausible",
  plateau_below_band: "event.mag_bound_plateau_below_band",
  pd_saturation: "event.mag_bound_pd_saturation",
  ml_saturation: "event.mag_bound_ml_saturation",
  mj_saturation: "event.mag_bound_mj_saturation",
  mb_saturation: "event.mag_bound_mb_saturation",
  mb_bb_saturation: "event.mag_bound_mb_bb_saturation",
  ms_20_saturation: "event.mag_bound_ms_20_saturation",
  ms_bb_saturation: "event.mag_bound_ms_bb_saturation",
  mwp_saturation: "event.mag_bound_mwp_saturation",
}

/** The out-of-region warning for a regional scale: Japan for Mj, else Taiwan. */
function outOfRegionKey(magType: string): string {
  return magType === "Mj"
    ? "event.mag_out_of_region_mj"
    : "event.mag_out_of_region"
}

/** A magnitude table value, two decimals: `6.58`, `≥6.58` for a lower bound. */
export function magnitudeValueText(
  mag: Pick<MagnitudeRow, "value" | "lower_bound">
): string {
  const text = fixed(mag.value, 2)
  return mag.lower_bound === true && text !== DASH
    ? `${LOWER_BOUND}${text}`
    : text
}

/** An ML / ML* / Mj value whose epicentre is outside the scale's region. */
export function magnitudeOutOfRegion(
  mag: Pick<MagnitudeRow, "mag_type" | "out_of_region">
): boolean {
  return mag.out_of_region === true && REGIONAL_TYPES.includes(mag.mag_type)
}

/**
 * A magnitude value's tooltip: why it is a lower bound (by `bound_reason`,
 * else in general), that it is outside its calibration region, that an Mj
 * focus is deeper than its formula's; null when none.
 */
export function magnitudeValueTip(
  mag: Pick<
    MagnitudeRow,
    | "mag_type"
    | "lower_bound"
    | "out_of_region"
    | "deep_source"
    | "bound_reason"
  >,
  t: Translate
): string | null {
  const lines: string[] = []
  if (mag.lower_bound === true) {
    const reason = mag.bound_reason ?? null
    const key =
      reason !== null && Object.hasOwn(BOUND_REASON_KEY, reason)
        ? BOUND_REASON_KEY[reason]
        : "event.mag_lower_bound"
    lines.push(t(key))
  }
  if (magnitudeOutOfRegion(mag)) {
    lines.push(t(outOfRegionKey(mag.mag_type)))
  }
  if (magnitudeDeepSource(mag)) {
    lines.push(t("event.mag_deep_source"))
  }
  return lines.length > 0 ? lines.join("\n") : null
}

/**
 * The reasons the page has words for why a magnitude may be inaccurate
 * (`MagnitudeRow.warnings`), each filled with the numbers the engine
 * formatted: the near-field Mw's S windows shorter than the source
 * duration, a moment magnitude off the others' median, a value below
 * another scale's lower bound, stations within one rupture length, a large
 * station scatter, few stations.
 */
const MAG_WARNING_KEYS: readonly string[] = [
  "event.mag_warning.short_window",
  "event.mag_warning.moment_mismatch",
  "event.mag_warning.below_lower_bound",
  "event.mag_warning.near_rupture",
  "event.mag_warning.scatter",
  "event.mag_warning.few_stations",
]

/** No warnings: one shared empty list, so a selector returns the same value. */
export const NO_WARNINGS: MessageView[] = []

/**
 * A magnitude's warnings: none for a value not shown (not finite), or when
 * absent (an older payload) or malformed.
 */
export function magnitudeWarnings(
  mag:
    { value: number | null; warnings?: MessageView[] | null } | null | undefined
): MessageView[] {
  const warnings = mag?.warnings
  return mag !== null &&
    mag !== undefined &&
    mag.value !== null &&
    Number.isFinite(mag.value) &&
    Array.isArray(warnings) &&
    warnings.length > 0
    ? warnings
    : NO_WARNINGS
}

/**
 * Why a magnitude may be inaccurate, one line per reason in the page's
 * language with the engine's numbers; a reason the page has no words for
 * reads as the general line, once. Empty without warnings.
 */
export function magnitudeWarningLines(
  warnings: readonly MessageView[] | null | undefined,
  t: Translate
): string[] {
  const lines: string[] = []
  for (const warning of warnings ?? []) {
    const key = typeof warning?.key === "string" ? warning.key : ""
    const line = MAG_WARNING_KEYS.includes(key)
      ? fill(t(key), warning.args ?? {})
      : t("event.mag_warning.unknown")
    if (!lines.includes(line)) {
      lines.push(line)
    }
  }
  return lines
}

/**
 * The warning mark's accessible name: `可能不準確：` and the reasons, so the
 * colour is never the only signal; null without a reason.
 */
export function magnitudeWarningLabel(
  lines: readonly string[],
  t: Translate
): string | null {
  return lines.length > 0
    ? fill(t("event.mag_warning_label"), {
        reasons: lines.join(t("event.mag_warning_sep")),
      })
    : null
}

/** An Mj value whose focus is deeper than Tsuboi's formula covers (60 km). */
export function magnitudeDeepSource(
  mag: Pick<MagnitudeRow, "mag_type" | "deep_source">
): boolean {
  return mag.deep_source === true && mag.mag_type === "Mj"
}

/**
 * The notes under the magnitude table: a value shown is a lower bound
 * (`lowerBound`), may be inaccurate (`warning`), an ML / ML* value shown is
 * outside Taiwan (`outOfRegion`), an Mj shown is outside Japan
 * (`mjOutOfRegion`) or for a focus deeper than 60 km (`deepSource`).
 */
export function magnitudeNotes(magnitudes: readonly MagnitudeRow[]): {
  lowerBound: boolean
  warning: boolean
  outOfRegion: boolean
  mjOutOfRegion: boolean
  deepSource: boolean
} {
  const shown = magnitudes.filter(
    (mag) => mag.value !== null && Number.isFinite(mag.value)
  )
  const outside = shown.filter(magnitudeOutOfRegion)
  return {
    lowerBound: shown.some((mag) => mag.lower_bound === true),
    warning: shown.some((mag) => magnitudeWarnings(mag).length > 0),
    outOfRegion: outside.some((mag) => mag.mag_type !== "Mj"),
    mjOutOfRegion: outside.some((mag) => mag.mag_type === "Mj"),
    deepSource: shown.some(magnitudeDeepSource),
  }
}

/**
 * Why a magnitude was not determined, from the engine's diagnostic for its
 * type. `out_of_range` names the formula's distance range, except for Mw*
 * where it is the broadband Green's-function store's; `saturated` (Md) says
 * whether Md passed 4.5 or the coda outlasted the records;
 * `record_starts_late` (triggered records) says how long before P a record
 * must start; `record_ends_early` what the end cut off (the coda for Md,
 * the peak for Mj). The teleseismic scales: `too_deep` names the depth
 * limit, `period_out_of_range` the period range, `no_data_in_window` how
 * many minutes after the origin the records must reach (the engine's
 * seconds, rounded up). Mww: `record_too_short` says when enough records
 * will exist, `HH:MM:SS` in the display zone `offsetSeconds` east of UTC;
 * `greens_failed` that the Green's functions could not be had; `poor_fit`
 * the misfit; `no_response` and `too_few_stations` add how many stations
 * were left out and why.
 */
export function magnitudeDiagnosticText(
  diag: MagnitudeDiagnosticView | undefined,
  t: Translate,
  offsetSeconds = 0
): string {
  const reason = reasonText(diag, t, offsetSeconds)
  const stations = diag ? mwwSkipText(diag, t) : null
  return stations
    ? fill(t("event.mag_reason_with_stations"), { reason, stations })
    : reason
}

/** Each reason a station was left out of Mww, its text's key. */
const MWW_SKIP_KEY: Partial<Record<string, string>> = {
  no_response: "event.mww_skip_no_response",
  no_poles_zeros: "event.mww_skip_no_poles_zeros",
  wrong_band: "event.mww_skip_wrong_band",
  record_too_short: "event.mww_skip_record_too_short",
  record_starts_late: "event.mww_skip_record_starts_late",
  gaps: "event.mww_skip_gaps",
  clipped: "event.mww_skip_clipped",
  greens_failed: "event.mww_skip_greens_failed",
  median_screen: "event.mww_skip_median_screen",
  misfit_screen: "event.mww_skip_misfit_screen",
  no_p_time: "event.mww_skip_no_p_time",
  out_of_range: "event.mww_skip_out_of_range",
}

/**
 * The stations Mww left out and why, from the detail of its `no_response`
 * or `too_few_stations` (`code=count;…`, most stations first): `8 站的響應
 * 沒有極零點（僅有靈敏度）、2 站記錄有缺口`. Unknown reasons are left out;
 * null when none is known.
 */
function mwwSkipText(
  diag: MagnitudeDiagnosticView,
  t: Translate
): string | null {
  if (
    diag.mag_type !== "Mww" ||
    !diag.detail ||
    (diag.reason !== "no_response" && diag.reason !== "too_few_stations")
  ) {
    return null
  }
  const parts = diag.detail.split(";").flatMap((item) => {
    const [code, count] = item.split("=")
    const key = code === undefined ? undefined : MWW_SKIP_KEY[code]
    const n = Number(count)
    return key && Number.isInteger(n) && n > 0
      ? [fill(t(key), { n: String(n) })]
      : []
  })
  return parts.length > 0 ? parts.join(t("event.mww_skip_separator")) : null
}

/** {@link magnitudeDiagnosticText}'s reason, without Mww's stations. */
function reasonText(
  diag: MagnitudeDiagnosticView | undefined,
  t: Translate,
  offsetSeconds: number
): string {
  if (!diag) {
    return t("event.mag_reason_unavailable")
  }
  switch (diag.reason) {
    case "no_origin":
      return t("event.cmt_reason_no_origin")
    case "no_response":
      return t("event.mag_reason_no_response")
    case "missing_horizontal":
      return t("event.mag_reason_missing_horizontal")
    case "missing_broadband_3c":
    case "no_broadband":
      return t("event.mag_reason_missing_broadband_3c")
    case "no_p_picks":
      return t("event.mag_reason_no_p_picks")
    case "insufficient_waveform":
    case "insufficient_window":
      return t("event.mag_reason_insufficient_waveform")
    case "record_starts_late":
      return diag.detail
        ? fill(t("event.mag_reason_record_starts_late_detail"), {
            need: diag.detail,
          })
        : t("event.mag_reason_record_starts_late")
    case "record_ends_early":
      switch (diag.detail) {
        case "coda":
          return t("event.mag_reason_record_ends_early_coda")
        case "peak":
          return t("event.mag_reason_record_ends_early_peak")
        default:
          return t("event.mag_reason_record_ends_early")
      }
    case "out_of_range":
      if (diag.mag_type === "Mw*") {
        return diag.detail
          ? fill(t("event.cmt_reason_out_of_range_detail"), {
              range: diag.detail,
            })
          : t("event.cmt_reason_out_of_range")
      }
      return diag.detail
        ? fill(t("event.mag_reason_out_of_range_detail"), {
            range: diag.detail,
          })
        : t("event.mag_reason_out_of_range")
    case "saturated":
      switch (diag.detail) {
        case "above_limit":
          return t("event.mag_reason_saturated_above_limit")
        case "record_limited":
          return t("event.mag_reason_saturated_record_limited")
        default:
          return t("event.mag_reason_saturated")
      }
    case "clipped":
      return t("event.mag_reason_clipped")
    case "low_snr":
      return diag.detail
        ? fill(t("event.cmt_reason_low_snr_detail"), {
            band: diag.detail,
            n: String(diag.n_valid),
            min: String(diag.min_stations),
          })
        : t("event.mag_reason_low_snr")
    case "no_gf":
      return t("event.mag_reason_no_gf")
    case "quality_failed":
    case "inversion_failed":
      return t("event.mag_reason_quality_failed")
    case "mag_disagreement":
      return diag.detail
        ? fill(t("event.cmt_reason_mag_disagreement_detail"), {
            detail: diag.detail,
          })
        : t("event.cmt_reason_mag_disagreement")
    case "too_deep":
      return diag.detail
        ? fill(t("event.mag_reason_too_deep_detail"), { limit: diag.detail })
        : t("event.mag_reason_too_deep")
    case "wrong_band":
      return t("event.mag_reason_wrong_band")
    case "period_out_of_range":
      return diag.detail
        ? fill(t("event.mag_reason_period_out_of_range_detail"), {
            range: diag.detail,
          })
        : t("event.mag_reason_period_out_of_range")
    case "no_data_in_window": {
      const seconds = Number(diag.detail)
      return diag.detail && Number.isFinite(seconds) && seconds > 0
        ? fill(t("event.mag_reason_no_data_in_window_detail"), {
            minutes: String(Math.ceil(seconds / 60)),
          })
        : t("event.mag_reason_no_data_in_window")
    }
    case "record_too_short": {
      const until = Number(diag.detail)
      return diag.detail && Number.isFinite(until)
        ? fill(t("event.mag_reason_record_too_short"), {
            time: clockLabel(until, offsetSeconds, 1),
          })
        : t("event.mag_reason_insufficient_waveform")
    }
    case "greens_failed":
      return t("event.mag_reason_greens_failed")
    case "poor_fit":
      return diag.detail
        ? fill(t("event.mag_reason_poor_fit"), { misfit: diag.detail })
        : t("event.mag_reason_quality_failed")
    case "no_waveforms":
      return t("event.mag_reason_no_waveforms")
    case "too_few_stations":
      return fill(t("event.mag_reason_too_few_stations"), {
        n: String(diag.n_valid),
        min: String(diag.min_stations),
      })
    default:
      return t("event.mag_reason_unavailable")
  }
}

/** Which out-of-date banners to show. A banner needs a result to be stale. */
export function staleBanners(
  event: Pick<
    EventView,
    "origin" | "origin_stale" | "magnitudes" | "magnitudes_stale"
  >
): { origin: boolean; magnitudes: boolean } {
  return {
    origin: event.origin !== null && event.origin_stale,
    magnitudes: event.magnitudes.length > 0 && event.magnitudes_stale,
  }
}

const HEADER_KEYS = new Set([
  "event.saved",
  "event.save_failed",
  "event.opened",
  "event.open_failed",
  "event.exported",
  "event.export_failed",
  "event.no_events_dir",
  "event.unknown_catalog_id",
])

const EVENTS_KEYS = new Set(["event.no_such_event"])

const PICK_KEYS = new Set([
  "event.auto_result",
  "event.auto_result_missing",
  "event.far_picks_relocated",
  "event.far_picks_relocated_again",
  "event.no_earthquake",
  "event.no_earthquake_missing",
  "event.loading",
  "event.no_channels",
  "event.no_data",
  "event.picker_not_built",
  "event.picker_model",
  "event.no_such_pick",
  "event.nothing_to_undo",
  "event.nothing_to_redo",
  "event.open_analyze_window",
])

const LOCATE_KEYS = new Set([
  "event.fallback_1d",
  "event.located_far",
  "event.global_model",
  "event.global_model_only",
  "event.global_model_outside",
  "event.other_model",
  "event.other_model_only",
  "event.other_model_outside",
  "event.unknown_model",
  "event.building_tables",
  "event.no_stations_for_tables",
  "event.need_picks",
])

const MAGNITUDE_KEYS = new Set([
  "event.no_magnitude",
  "event.locate_first",
  "event.global_stations_added",
  "event.global_stations_added_missing",
  "event.global_stations_relocated",
  "event.global_stations_relocated_missing",
  "event.global_stations_relocated_again",
  "event.global_stations_relocated_missing_again",
  "event.global_stations_failed",
  "event.global_stations_fetch_failed",
  "event.global_stations_none",
  "event.global_stations_no_data",
  "event.global_stations_all_in_scope",
  "event.global_stations_no_fdsn",
])

/**
 * Where the engine's message for the last action goes. Keys that belong to
 * one place go there; the rest (errors, cancel) go under the section of the
 * last action or job, `fallback`.
 */
export function messagePlace(
  key: string,
  fallback: MessagePlace
): MessagePlace {
  if (HEADER_KEYS.has(key)) {
    return "header"
  }
  if (EVENTS_KEYS.has(key)) {
    return "events"
  }
  if (PICK_KEYS.has(key)) {
    return "picks"
  }
  if (LOCATE_KEYS.has(key)) {
    return "locate"
  }
  if (MAGNITUDE_KEYS.has(key)) {
    return "magnitude"
  }
  return fallback
}

const FAILURE_KEYS = new Set([
  "event.error",
  "event.no_such_event",
  "event.no_such_pick",
  "event.save_failed",
  "event.open_failed",
  "event.export_failed",
  "event.no_events_dir",
  "event.unknown_catalog_id",
  "event.unknown_model",
  "event.picker_model",
  "event.picker_not_built",
  "event.no_data",
  "event.no_channels",
  "event.no_station_coordinates",
  "event.no_stations_for_tables",
  "event.no_magnitude",
  "event.global_stations_failed",
  "event.global_stations_fetch_failed",
  "event.global_stations_none",
  "event.global_stations_no_data",
])

/** Failures are drawn in `--danger`. */
export function isFailure(key: string): boolean {
  return FAILURE_KEYS.has(key)
}

/**
 * The notes that name the models a locate used and passed over (`desk_note`
 * in the engine), and the far picks' relocation notes.
 */
const MODEL_NOTE_KEYS = new Set([
  "event.located_far",
  "event.far_picks_relocated",
  "event.far_picks_relocated_again",
  "event.global_stations_relocated",
  "event.global_stations_relocated_missing",
  "event.global_stations_relocated_again",
  "event.global_stations_relocated_missing_again",
  "event.global_model",
  "event.global_model_only",
  "event.global_model_outside",
  "event.other_model",
  "event.other_model_only",
  "event.other_model_outside",
])

/** The arguments of those notes that carry a model's catalogue name. */
const MODEL_ARGS = ["model", "chosen_model", "regional", "far_model"] as const

/**
 * A message as text, or null when it has none. With the engine's catalogue
 * `models`, a note naming the models a locate used names them in the
 * page's language ([`localModelName`]). A note whose regional solution
 * timed the arrivals beyond 1000 km in the global table (`far_model`) names
 * both as its `model` (`event.model_with_far`).
 */
export function messageText(
  message: MessageView | null,
  t: Translate,
  models: readonly VelocityModelView[] = []
): string | null {
  if (!message) {
    return null
  }
  let args = message.args
  if (MODEL_NOTE_KEYS.has(message.key) && models.length > 0) {
    args = { ...args }
    for (const arg of MODEL_ARGS) {
      const name = args[arg]
      if (name !== undefined) {
        args[arg] = localModelName(name, models, t)
      }
    }
  }
  if (MODEL_NOTE_KEYS.has(message.key) && args.far_model !== undefined) {
    args = {
      ...args,
      model: fill(t("event.model_with_far"), {
        model: args.model ?? "",
        far_model: args.far_model,
      }),
    }
  }
  const text = fill(t(message.key), args)
  return text === "" ? null : text
}

/**
 * Why a section's action is disabled, as text. While a job runs every
 * section but the running one says to wait; the running one shows its
 * spinner instead. Otherwise the engine's prerequisite, else `local`.
 */
export function disabledReason(
  section: Section,
  pending: string | null,
  prerequisite: MessageView | null,
  t: Translate,
  local: MessageView | null = null
): string | null {
  if (pending !== null) {
    return runningSection(pending) === section ? null : t(BUSY)
  }
  if (prerequisite && prerequisite.key !== BUSY) {
    return messageText(prerequisite, t)
  }
  return messageText(local, t)
}

/** The pending job of 加入全球測站 (`add_global_stations`) while it lists and fetches. */
const GLOBAL_STATIONS = "global_stations"
const ALL_IN_SCOPE = "event.global_stations_all_in_scope"

/** How 加入全球測站 is drawn: the 2 規模 button and the 4 定位 offer. */
export interface GlobalStationsAction {
  /** Disabled: running, or refused for `title`'s reason. */
  disabled: boolean
  /** Running: listing or fetching the stations. */
  running: boolean
  /** The tooltip: why it cannot run (the engine's `block`), else what it does. */
  title: string
  /**
   * The 4 定位 section offers it: the origin was located in a global table
   * and some listed station is not in the scope yet.
   */
  suggest: boolean
}

/**
 * 加入全球測站 from the engine's `global_stations`: refused while any job
 * runs (its own shows as running), and for the engine's reason otherwise.
 */
export function globalStationsAction(
  event: Pick<EventView, "pending" | "global_stations">,
  t: Translate
): GlobalStationsAction {
  const running = event.pending === GLOBAL_STATIONS
  const block = event.global_stations.block
  const reason = running
    ? null
    : event.pending !== null
      ? t(BUSY)
      : messageText(block, t)
  return {
    disabled: running || reason !== null,
    running,
    title: reason ?? t("event.add_global_stations_tip"),
    suggest: event.global_stations.suggested && block?.key !== ALL_IN_SCOPE,
  }
}

// ------------------------------------------------------------------ picks

export type Polarity = "up" | "down" | "unknown"
export type Phase = "P" | "S"

export function polarityOf(text: string): Polarity {
  const lower = text.toLowerCase()
  return lower === "up" || lower === "down" ? lower : "unknown"
}

/** Click order ▲ → ▼ → ? → ▲, in the casing `set_polarity` expects. */
export function nextPolarity(current: string): "Up" | "Down" | "Unknown" {
  switch (polarityOf(current)) {
    case "up":
      return "Down"
    case "down":
      return "Unknown"
    case "unknown":
      return "Up"
  }
}

export function polarityGlyph(current: string): string {
  switch (polarityOf(current)) {
    case "up":
      return "▲"
    case "down":
      return "▼"
    case "unknown":
      return "?"
  }
}

/** Click order 0 → 1 → 2 → 3 → 4 → 0. */
export function nextWeight(current: number): number {
  const whole = Number.isFinite(current) ? Math.round(current) : 0
  return whole >= 4 || whole < 0 ? 0 : whole + 1
}

export interface PickRow {
  /** The pick's workspace id: the row key, and what pick commands take. */
  id: string
  nslc: string
  station: string
  code: string
  component: string
  phase: string
  time: number
  polarity: Polarity
  weight: number
  /** From the origin's arrival for this station and phase; null without one. */
  residual: number | null
  source: string
  method: string
  probability: number | null
}

/** "Manual" from the engine, "manual" from older senders. */
export function isManual(pick: { source: string }): boolean {
  return pick.source.toLowerCase() === "manual"
}

export function isPhase(phase: string): phase is Phase {
  return phase === "P" || phase === "S"
}

/**
 * The pick table: stations in the order of their first pick, P before S
 * within a station, each with its residual from the origin.
 */
export function pickRows(
  event: Pick<EventView, "picks" | "origin">
): PickRow[] {
  const residuals = new Map<string, number | null>()
  for (const arrival of event.origin?.arrivals ?? []) {
    if (arrival.phase) {
      residuals.set(
        `${stationKey(arrival.nslc)}\t${arrival.phase}`,
        arrival.residual
      )
    }
  }
  const first = new Map<string, number>()
  for (const pick of event.picks) {
    const station = stationKey(pick.nslc)
    const time = Number.isFinite(pick.time) ? pick.time : Infinity
    first.set(station, Math.min(first.get(station) ?? Infinity, time))
  }
  const rows = event.picks.map((pick, index) => {
    const station = stationKey(pick.nslc)
    return {
      index,
      row: {
        id: pick.id,
        nslc: pick.nslc,
        station,
        code: stationCode(pick.nslc),
        component: componentLetter(pick.nslc),
        phase: pick.phase,
        time: pick.time,
        polarity: polarityOf(pick.polarity),
        weight: pick.weight,
        residual: residuals.get(`${station}\t${pick.phase}`) ?? null,
        source: pick.source,
        method: pick.method,
        probability: pick.probability,
      },
    }
  })
  const phaseRank = (phase: string) =>
    phase === "P" ? 0 : phase === "S" ? 1 : 2
  rows.sort((a, b) => {
    const byStation = compare(
      first.get(a.row.station) ?? Infinity,
      first.get(b.row.station) ?? Infinity
    )
    if (byStation !== 0) {
      return byStation
    }
    if (a.row.station !== b.row.station) {
      return a.row.station < b.row.station ? -1 : 1
    }
    return phaseRank(a.row.phase) - phaseRank(b.row.phase) || a.index - b.index
  })
  return rows.map((item) => item.row)
}

/**
 * The wave row that shows a pick: its own channel, else the first row of the
 * same station, else null (the station has no row).
 */
export function rowForPick(rows: string[], nslc: string): string | null {
  if (rows.includes(nslc)) {
    return nslc
  }
  const station = stationKey(nslc)
  return rows.find((row) => stationKey(row) === station) ?? null
}

export interface ArrivalRow {
  key: string
  code: string
  component: string
  phase: string
  /** The pick time of this station and phase; null when there is none. */
  time: number | null
  distance_km: number | null
  azimuth: number | null
  residual: number | null
  weight: number | null
  used: boolean
}

/** The origin's arrivals by distance, with the pick time to show in the display zone. */
export function arrivalRows(
  event: Pick<EventView, "picks" | "origin">
): ArrivalRow[] {
  const times = new Map<string, number>()
  for (const pick of event.picks) {
    times.set(`${stationKey(pick.nslc)}\t${pick.phase}`, pick.time)
  }
  const rows = (event.origin?.arrivals ?? []).map((arrival, index) => ({
    index,
    row: {
      key: `${arrival.nslc}\t${arrival.phase ?? ""}\t${index}`,
      code: stationCode(arrival.nslc),
      component: componentLetter(arrival.nslc),
      phase: arrival.phase ?? DASH,
      time: arrival.phase
        ? (times.get(`${stationKey(arrival.nslc)}\t${arrival.phase}`) ?? null)
        : null,
      distance_km: arrival.distance_km,
      azimuth: arrival.azimuth,
      residual: arrival.residual,
      weight: arrival.weight,
      used: arrival.used,
    },
  }))
  const distance = (value: number | null) =>
    value !== null && Number.isFinite(value) ? value : Infinity
  rows.sort(
    (a, b) =>
      compare(distance(a.row.distance_km), distance(b.row.distance_km)) ||
      a.index - b.index
  )
  return rows.map((item) => item.row)
}

/** -1, 0 or 1; works with infinities, unlike subtraction. */
function compare(a: number, b: number): number {
  return a < b ? -1 : a > b ? 1 : 0
}

// --------------------------------------------------------------- commands

/**
 * `auto_pick` over the wave rows and window on screen. A live window is
 * resolved with the engine's `now`. Returns a reason instead when it cannot
 * be built.
 */
export function autoPickCommand(
  view: { rows: { nslc: string }[]; window: TimeWindow },
  now: number
): { cmd: EventCommand } | { reason: MessageView } {
  const channels = view.rows.flatMap((row) => {
    const nslc = toNslc(row.nslc)
    return nslc ? [nslc] : []
  })
  if (channels.length === 0) {
    return { reason: { key: "event.autopick_no_rows", args: {} } }
  }
  if (view.window.kind === "live" && !Number.isFinite(now)) {
    return { reason: { key: "event.autopick_no_clock", args: {} } }
  }
  const { t0, t1 } = windowEdges(view.window, now)
  return { cmd: { type: "auto_pick", channels, t0, t1 } }
}

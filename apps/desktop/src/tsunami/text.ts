import type {
  Provenance,
  TsunamiArea,
  TsunamiCatalog,
  TsunamiCaution,
  TsunamiError,
  TsunamiModelId,
  TsunamiParameter,
  TsunamiRunView,
  TsunamiScaling,
} from "@/engine/tsunami.ts"
import { localStamp, zoneLabel } from "@/event/format.ts"
import { fill } from "@/i18n/fill.ts"
import { formatTick, powerOfTen } from "@/lib/chartAxis.ts"
import {
  CAUTION_SECTION,
  ERROR_KEYS,
  GIVER_KEYS,
  METHOD_KEYS,
  PARAMETER_KEYS,
  WORD_KEYS,
} from "./keys.ts"

/** What the texts of the window need besides their value. */
export interface TextContext {
  t: (key: string) => string
  locale: string
  offsetSeconds: number
  catalog: TsunamiCatalog | null
}

const DASH = "\u2014"
const EN_DASH = "\u2013"

function known(list: readonly string[], key: string): boolean {
  return list.includes(key)
}

/** A place's latitude or longitude: `23.85°N`, `121.60°E`; past 180 is west. */
export function latText(lat: number, decimals = 2): string {
  return `${Math.abs(lat).toFixed(decimals)}°${lat < 0 ? "S" : "N"}`
}

export function lonText(lon: number, decimals = 2): string {
  const turned = ((((lon + 180) % 360) + 360) % 360) - 180
  return `${Math.abs(turned).toFixed(decimals)}°${turned < 0 ? "W" : "E"}`
}

export function areaText(
  { west, east, south, north }: TsunamiArea,
  decimals = 1
): string {
  const lon = `${lonText(west, decimals)}${EN_DASH}${lonText(east, decimals)}`
  const lat = `${latText(south, decimals)}${EN_DASH}${latText(north, decimals)}`
  return `${lon} · ${lat}`
}

/** `1234567` as `1,234,567`. */
export function countText(value: number): string {
  return String(Math.round(value)).replace(/\B(?=(\d{3})+$)/g, ",")
}

/** `3.98×10²²`, for values no one reads digit by digit. */
export function powerText(value: number, decimals = 2): string {
  if (!(Math.abs(value) > 0) || !Number.isFinite(value)) {
    return "0"
  }
  let exponent = Math.floor(Math.log10(Math.abs(value)))
  let mantissa = Number((value / 10 ** exponent).toFixed(decimals))
  if (Math.abs(mantissa) >= 10) {
    mantissa /= 10
    exponent += 1
  }
  return `${formatTick(mantissa, decimals)}×${powerOfTen(exponent)}`
}

/** A length of time: hours and minutes, minutes and seconds, or seconds. */
export function durationText(
  seconds: number,
  t: (key: string) => string
): string {
  const whole = Math.max(0, Math.round(seconds))
  if (whole >= 3600) {
    const minutes = Math.round(whole / 60)
    return fill(t("tsunami.dur_hm"), {
      h: String(Math.floor(minutes / 60)),
      m: String(minutes % 60),
    })
  }
  return whole >= 60
    ? fill(t("tsunami.dur_ms"), {
        m: String(Math.floor(whole / 60)),
        s: String(whole % 60),
      })
    : fill(t("tsunami.dur_s"), { s: String(whole) })
}

/** A time after the origin to the minute: `1:05` is an hour and 5 minutes. */
export function afterText(seconds: number | null): string {
  if (seconds === null) {
    return DASH
  }
  const minutes = Math.round(seconds / 60)
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}`
}

/** What the engine says is left, and of what. */
export function etaText(
  run: Pick<TsunamiRunView, "eta_s" | "eta_of">,
  t: (key: string) => string
): string {
  if (run.eta_s === null) {
    return t("tsunami.eta_unknown")
  }
  return fill(
    t(run.eta_of === "run" ? "tsunami.eta_run" : "tsunami.eta_stage"),
    { time: durationText(run.eta_s, t) }
  )
}

export function megabytes(bytes: number): string {
  return `${(bytes / 1e6).toFixed(1)} MB`
}

/** The progress of a stage in its own unit; null without a total. */
export function countedText(
  run: Pick<TsunamiRunView, "stage" | "done" | "total">,
  t: (key: string) => string
): string | null {
  if (run.total <= 0) {
    return null
  }
  if (run.stage === "bathymetry") {
    return `${(run.done / 1e6).toFixed(1)} / ${megabytes(run.total)}`
  }
  const done = countText(run.done)
  const total = countText(run.total)
  if (run.stage === "source" || run.stage === "solve") {
    return fill(
      t(
        run.stage === "source" ? "tsunami.count_faults" : "tsunami.count_steps"
      ),
      { done, total }
    )
  }
  return `${done} / ${total}`
}

/** `Japan` for `JP`, in the page's language. */
export function countryName(code: string, locale: string): string {
  try {
    return new Intl.DisplayNames([locale], { type: "region" }).of(code) ?? code
  } catch {
    return code
  }
}

/** Whether a language can read the names the networks of East Asia give. */
function readsHan(locale: string): boolean {
  return locale.startsWith("zh") || locale === "ja"
}

/** A station's or a zone's name for the page's language. */
export function placeName(
  { name, name_en }: { name: string; name_en: string },
  locale: string
): string {
  return readsHan(locale) || name_en === "" ? name : name_en
}

/** A relation's authors and what it is for: one paper can have two. */
export function scalingName(
  { name, setting }: Pick<TsunamiScaling, "name" | "setting">,
  t: (key: string) => string
): string {
  return `${name} · ${t(`tsunami.setting_${setting}`)}`
}

export function wordText(word: string, ctx: TextContext): string {
  if (known(WORD_KEYS, word)) {
    return ctx.t(`tsunami.word_${word}`)
  }
  const scaling = ctx.catalog?.scalings.find((s) => s.id === word)
  return scaling === undefined
    ? (ctx.catalog?.models.find((m) => m.id === word)?.name ?? word)
    : scalingName(scaling, ctx.t)
}

export function flagText(value: boolean, t: (key: string) => string): string {
  return t(value ? "tsunami.yes" : "tsunami.no")
}

/** A parameter's value without its unit. */
export function parameterValue(
  parameter: Pick<TsunamiParameter, "key" | "value" | "decimals">,
  ctx: TextContext
): string {
  const { value, decimals, key } = parameter
  switch (value.type) {
    case "number":
      if (key === "m0") {
        return powerText(value.value, decimals)
      }
      return decimals === 0 && Math.abs(value.value) >= 10_000
        ? countText(value.value)
        : formatTick(value.value, decimals)
    case "text":
      return value.value
    case "word":
      return wordText(value.value, ctx)
    case "flag":
      return flagText(value.value, ctx.t)
    case "time":
      return `${localStamp(value.value, ctx.offsetSeconds)} ${zoneLabel(ctx.offsetSeconds)}`
    case "area":
      return areaText(value.value, decimals)
    case "none":
      return DASH
  }
}

/** A parameter's name; `n` is the grid it is about, from 1. */
export function parameterLabel(
  key: string,
  t: (key: string) => string,
  n = 1
): string {
  return known(PARAMETER_KEYS, key)
    ? fill(t(`tsunami.param_${key}`), { n: String(n) })
    : key
}

export function methodText(method: string, t: (key: string) => string): string {
  return known(METHOD_KEYS, method) ? t(`tsunami.method_${method}`) : method
}

/** How a value's origin is marked: its short name, and how much to trust it. */
export interface ProvenanceMark {
  id:
    | "entered"
    | "event"
    | "derived"
    | "default"
    | "assumed"
    | "missing"
    | "unused"
  label: string
}

export function provenanceMark(
  provenance: Provenance,
  t: (key: string) => string
): ProvenanceMark {
  const id = typeof provenance === "object" ? "event" : provenance
  return { id, label: t(`tsunami.from_${id}`) }
}

/** Why a value is what it is: who gave it, or how it was found. */
export function provenanceReason(
  parameter: Pick<TsunamiParameter, "provenance" | "method">,
  t: (key: string) => string
): string {
  const { provenance, method } = parameter
  const giver =
    typeof provenance !== "object"
      ? null
      : known(GIVER_KEYS, provenance.event)
        ? t(`tsunami.giver_${provenance.event}`)
        : provenance.event
  const reason = method === "" ? null : methodText(method, t)
  return [giver, reason].filter((part) => part !== null).join(" · ")
}

/** Whether a model floods land: its heights at the coast are read as they are. */
export function floodsLand(
  catalog: TsunamiCatalog | null,
  model: TsunamiModelId | undefined
): boolean {
  return catalog?.models.find((m) => m.id === model)?.inundation ?? false
}

/** Numbers in a caution: whole from 20 up, else with what decimals they need. */
function cautionNumber(value: number): string {
  return Math.abs(value) >= 20 ||
    formatTick(value, 0) === formatTick(value, 2).replace(/\.00$/, "")
    ? formatTick(value, 0)
    : formatTick(value, 2).replace(/0$/, "")
}

export function cautionText(
  { key, values }: TsunamiCaution,
  t: (key: string) => string
): string {
  return key in CAUTION_SECTION
    ? fill(
        t(`tsunami.caution_${key}`),
        Object.fromEntries(values.map((v, i) => [String(i), cautionNumber(v)]))
      ).replace(/(\d) (?=k?m\b|MPa\b)/g, "$1\u00a0")
    : key
}

/** Why a request cannot run, or why a run ended. */
export function errorText(
  { key, what, message }: TsunamiError,
  t: (key: string) => string
): string {
  // The texts around it say what the engine's own first words do.
  const detail = message.replace(
    /^(\w+ is not usable|a data file is damaged): /,
    ""
  )
  if (what !== null) {
    // `faults` is the table of rectangles, which is no parameter.
    const name =
      what === "faults" ? t("tsunami.faults_title") : parameterLabel(what, t)
    if (key === "missing") {
      return fill(t("tsunami.need_value"), { name })
    }
    const range = / is not between (\S+) and (\S+)$/.exec(detail)
    return range === null
      ? fill(t("tsunami.bad_value"), { name, message: detail })
      : fill(t("tsunami.out_of_range"), {
          name,
          least: range[1]!,
          most: range[2]!,
        })
  }
  if (key === "start") {
    return fill(t("tsunami.error_start"), { message })
  }
  return known(ERROR_KEYS, key)
    ? fill(t(`tsunami.error_${key}`), { message: detail })
    : message
}

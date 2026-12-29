import { readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { parseSync } from "vite"
import { expect, it } from "vitest"

import {
  BUNDLED_VELOCITY_MODELS,
  type ChannelSourceMode,
  type GeneralSettings,
  type ImportMode,
  type JobStage,
  type MonitorView,
  type QcReason,
  type ResponseMatchStatus,
  type SectionName,
} from "@/engine/client.ts"
import type { SourceProtocol, SourceStatusView } from "@/engine/sources.ts"
import {
  PARAMETER_GROUPS,
  SCALING_SETTINGS,
  TSUNAMI_STAGES,
  TSUNAMI_STATES,
} from "@/engine/tsunami.ts"
import type { HealthLevel } from "@/shell/stationHealth.ts"
import { COUNTED_SUMMARY_KINDS, PROBLEM_CODES } from "@/state/backup.ts"
import type { DeskScope } from "@/state/review.ts"
import type { MapBase } from "@/state/workspace.ts"
import {
  CAUTION_SECTION,
  ERROR_KEYS,
  GIVER_KEYS,
  METHOD_KEYS,
  PARAMETER_KEYS,
  WORD_KEYS,
} from "@/tsunami/keys.ts"
import { LAYERS, MARK_KINDS, PANELS } from "@/tsunami/tabs.ts"
import type { ProvenanceMark } from "@/tsunami/text.ts"
import { CHANNEL_STATUS_META, CHANNEL_STATUS_ORDER } from "@/wave/rows.ts"
import { SPECTRO_PALETTES } from "@/wave/spectro.ts"
import { LOCALES, localeKeys } from "./index.ts"

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))
const REPO_ROOT = join(SRC_ROOT, "..", "..", "..")

function walk(dir: string, accept: (name: string) => boolean, out: string[]) {
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, ent.name)
    if (ent.isDirectory()) {
      if (ent.name !== "target" && ent.name !== "node_modules") {
        walk(full, accept, out)
      }
    } else if (accept(ent.name)) {
      out.push(full)
    }
  }
}

/** The page's sources: `.ts` and `.tsx` under `src/`, tests excluded. */
function sourceFiles(): string[] {
  const out: string[] = []
  walk(
    SRC_ROOT,
    (name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name),
    out
  )
  return out
}

/** The engine's and the shell's Rust sources, which send message keys. */
function rustFiles(): string[] {
  const out: string[] = []
  const rs = (name: string) => name.endsWith(".rs")
  walk(join(REPO_ROOT, "crates"), rs, out)
  walk(join(REPO_ROOT, "apps", "desktop", "src-tauri", "src"), rs, out)
  return out
}

/**
 * The members of a string union. Written as a record so that a member added
 * to the union and missing here (or one removed) is a type error.
 */
function members<T extends string>(record: Record<T, true>): T[] {
  return Object.keys(record) as T[]
}

/**
 * Every key the page builds from a template literal: `` `<prefix>${x}` ``,
 * with the values `x` can take. Each value set comes from the union type or
 * the constant array the value is typed by, so a new member without a key
 * fails here. A template in `src/` that is not listed fails too.
 */
const DYNAMIC_KEYS: { prefix: string; values: readonly string[] }[] = [
  // Record<ChannelHealthStatus, …>: one entry per channel state.
  { prefix: "wave.status_", values: Object.keys(CHANNEL_STATUS_META) },
  { prefix: "wave.status_desc_", values: Object.keys(CHANNEL_STATUS_META) },
  // The short reason on a wave label's second line: every state but ready.
  {
    prefix: "wave.reason_",
    values: CHANNEL_STATUS_ORDER.filter((status) => status !== "ready"),
  },
  {
    prefix: "live.health.",
    values: members<HealthLevel>({
      ok: true,
      warn: true,
      danger: true,
      none: true,
    }),
  },
  {
    prefix: "qc.reason_",
    values: members<QcReason>({
      dead_channel: true,
      clipped: true,
      baseline_drift: true,
      teleseismic: true,
    }),
  },
  {
    prefix: "monitor.state_",
    values: members<MonitorView["state"]>({
      stopped: true,
      running: true,
      no_data: true,
      error: true,
    }),
  },
  {
    // `starting`: the page's own phase before the engine's first status.
    prefix: "source.",
    values: members<SourceStatusView["phase"] | "starting">({
      starting: true,
      connecting: true,
      connected: true,
      reconnecting: true,
      error: true,
      disconnected: true,
    }),
  },
  {
    prefix: "sources.proto_",
    values: members<SourceProtocol>({
      seedlink: true,
      fdsn: true,
      winston: true,
      earthworm: true,
    }),
  },
  {
    prefix: "job.",
    values: members<JobStage>({
      loading: true,
      model: true,
      picking: true,
      associating: true,
      locating: true,
      magnitudes: true,
      global_query: true,
      global_adding: true,
      far_picking: true,
      far_repicking: true,
      depth_phases: true,
      greens: true,
      centroid: true,
    }),
  },
  {
    prefix: "review.shell.scope_",
    values: members<Extract<DeskScope, { id: string }>["kind"]>({
      auto: true,
      catalog: true,
      saved: true,
    }),
  },
  { prefix: "settings.palette_", values: SPECTRO_PALETTES },
  {
    prefix: "settings.theme_",
    values: members<GeneralSettings["theme"]>({
      system: true,
      light: true,
      dark: true,
    }),
  },
  { prefix: "lang.", values: LOCALES },
  {
    prefix: "map.base_",
    values: members<MapBase>({ standard: true, terrain: true, streets: true }),
  },
  {
    prefix: "cd.mode_",
    values: members<ChannelSourceMode>({
      live: true,
      file: true,
      history: true,
    }),
  },
  {
    prefix: "cd.resp_",
    values: members<ResponseMatchStatus>({
      matched_db: true,
      matched_metadata: true,
      out_of_range: true,
      missing: true,
    }),
  },
  {
    // `discord` is never in an archive (its webhook URLs are secrets).
    prefix: "backup.section.",
    values: members<Exclude<SectionName, "discord">>({
      general: true,
      time: true,
      sources: true,
      subscriptions: true,
      stations: true,
      monitor: true,
      locate: true,
      display: true,
      channel_prefs: true,
      map: true,
      keybindings: true,
      workspace: true,
      window: true,
      responses: true,
    }),
  },
  { prefix: "backup.problem.", values: PROBLEM_CODES },
  {
    prefix: "backup.summary.",
    values: COUNTED_SUMMARY_KINDS.flatMap((kind) => [
      `${kind}_one`,
      `${kind}_other`,
    ]),
  },
  // Every bundled travel-time model's name (src/event/panel.ts modelName):
  // the catalogue's own name never shows for a shipped model.
  {
    prefix: "velocity.model.",
    values: BUNDLED_VELOCITY_MODELS.map((model) => model.id),
  },
  {
    prefix: "backup.mode_",
    values: members<ImportMode>({ overwrite: true, merge: true, skip: true }),
  },
  { prefix: "tsunami.param_", values: PARAMETER_KEYS },
  { prefix: "tsunami.method_", values: METHOD_KEYS },
  { prefix: "tsunami.caution_", values: Object.keys(CAUTION_SECTION) },
  { prefix: "tsunami.word_", values: WORD_KEYS },
  { prefix: "tsunami.giver_", values: GIVER_KEYS },
  { prefix: "tsunami.error_", values: ERROR_KEYS },
  { prefix: "tsunami.setting_", values: SCALING_SETTINGS },
  {
    prefix: "tsunami.from_",
    values: members<ProvenanceMark["id"]>({
      entered: true,
      event: true,
      derived: true,
      default: true,
      assumed: true,
      missing: true,
      unused: true,
    }),
  },
  { prefix: "tsunami.group_", values: PARAMETER_GROUPS },
  { prefix: "tsunami.stage_", values: TSUNAMI_STAGES },
  { prefix: "tsunami.state_", values: TSUNAMI_STATES },
  { prefix: "tsunami.layer_", values: LAYERS },
  { prefix: "tsunami.legend_", values: LAYERS },
  { prefix: "tsunami.mark_", values: MARK_KINDS },
  { prefix: "tsunami.panel_", values: PANELS },
  // What a model can do, and the sides of an area.
  {
    prefix: "tsunami.can_",
    values: ["inundation", "friction", "coriolis"],
  },
  { prefix: "tsunami.side_", values: ["west", "east", "south", "north"] },
]

/** A key prefix as a template literal starts: `wave.status_`, `source.`. */
const KEY_PREFIX = /^[a-z][a-zA-Z0-9_-]*\.[a-zA-Z0-9_.-]*$/

interface Node {
  type: string
  start: number
  [field: string]: unknown
}

function isNode(value: unknown): value is Node {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { type?: unknown }).type === "string"
  )
}

function visit(node: Node, fn: (node: Node) => void) {
  fn(node)
  for (const value of Object.values(node)) {
    if (Array.isArray(value)) {
      for (const item of value) {
        if (isNode(item)) {
          visit(item, fn)
        }
      }
    } else if (isNode(value)) {
      visit(value, fn)
    }
  }
}

interface Quasi {
  value: { cooked: string | null; raw: string }
}

interface Scan {
  /** Every string literal and substitution-free template in `src/`. */
  strings: Set<string>
  /** Template literals that start like a key: `file:line prefix…tail`. */
  templates: { where: string; prefix: string; tail: string; holes: number }[]
  /** `"prefix." + x`: keys built in a way the test cannot see. */
  concatenated: string[]
}

let scanned: Scan | null = null

function scan(): Scan {
  if (scanned) {
    return scanned
  }
  const result: Scan = { strings: new Set(), templates: [], concatenated: [] }
  for (const file of sourceFiles()) {
    const text = readFileSync(file, "utf8")
    const where = (node: Node) =>
      `${file.slice(SRC_ROOT.length + 1)}:${text.slice(0, node.start).split("\n").length}`
    const program = parseSync(file, text).program as unknown as Node
    visit(program, (node) => {
      if (node.type === "Literal" && typeof node.value === "string") {
        result.strings.add(node.value)
      } else if (node.type === "TemplateLiteral") {
        const quasis = node.quasis as Quasi[]
        const holes = (node.expressions as unknown[]).length
        const head = quasis[0]?.value.cooked ?? ""
        if (holes === 0) {
          result.strings.add(head)
        } else if (KEY_PREFIX.test(head)) {
          result.templates.push({
            where: where(node),
            prefix: head,
            tail: quasis[quasis.length - 1]?.value.cooked ?? "",
            holes,
          })
        }
      } else if (
        node.type === "BinaryExpression" &&
        node.operator === "+" &&
        isNode(node.left) &&
        node.left.type === "Literal" &&
        typeof node.left.value === "string" &&
        KEY_PREFIX.test(node.left.value) &&
        /[._]$/.test(node.left.value)
      ) {
        result.concatenated.push(`${where(node)} ${node.left.value}`)
      }
    })
  }
  scanned = result
  return result
}

it("locales share one key set", () => {
  const [first, ...rest] = LOCALES
  const keys = localeKeys(first)
  expect(keys.length).toBeGreaterThan(60)
  for (const locale of rest) {
    expect(localeKeys(locale)).toEqual(keys)
  }
})

it('every literal t("...") key in src/ exists in locales', () => {
  const known = new Set(localeKeys(LOCALES[0]))
  const missing: string[] = []
  for (const file of sourceFiles()) {
    const src = readFileSync(file, "utf8")
    for (const m of src.matchAll(
      /\b(?:t\(|translate\(\s*\w+\s*,)\s*"([a-zA-Z0-9_.-]+)"\s*\)/g
    )) {
      const key = m[1]
      if (key && !known.has(key)) {
        missing.push(`${file.slice(SRC_ROOT.length + 1)}: ${key}`)
      }
    }
  }
  expect(missing).toEqual([])
})

it("every value of a dynamic key family has a key in every locale", () => {
  for (const locale of LOCALES) {
    const known = new Set(localeKeys(locale))
    const missing = DYNAMIC_KEYS.flatMap(({ prefix, values }) =>
      values.map((value) => `${prefix}${value}`)
    ).filter((key) => !known.has(key))
    expect({ locale, missing }).toEqual({ locale, missing: [] })
  }
})

it("every key built from a template in src/ is a listed dynamic family", () => {
  const listed = new Set(DYNAMIC_KEYS.map((family) => family.prefix))
  const unlisted = scan()
    .templates.filter(
      (item) => item.holes !== 1 || item.tail !== "" || !listed.has(item.prefix)
    )
    .map((item) => `${item.where} \`${item.prefix}\${…}${item.tail}\``)
  expect(unlisted).toEqual([])
  // Concatenation hides the family from this test: use a template.
  expect(scan().concatenated).toEqual([])
})

it("every locale key is used: a literal in src/ or the engine, or a dynamic family", () => {
  const { strings } = scan()
  const rust = new Set<string>()
  for (const file of rustFiles()) {
    const text = readFileSync(file, "utf8")
    for (const m of text.matchAll(
      /"([a-z][a-zA-Z0-9_-]*(?:\.[a-zA-Z0-9_-]+)+)"/g
    )) {
      rust.add(m[1] ?? "")
    }
  }
  const dynamic = new Set(
    DYNAMIC_KEYS.flatMap(({ prefix, values }) =>
      values.map((value) => `${prefix}${value}`)
    )
  )
  const unused = localeKeys(LOCALES[0]).filter(
    (key) => !strings.has(key) && !rust.has(key) && !dynamic.has(key)
  )
  expect(unused).toEqual([])
})

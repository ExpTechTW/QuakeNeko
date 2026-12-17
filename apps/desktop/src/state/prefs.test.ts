import { createElement } from "react"
import { renderToString } from "react-dom/server"
import { describe, expect, it } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type ConfigView,
} from "@/engine/client.ts"
import { ConfigMirror, useSection, type ConfigState } from "./config.ts"
import {
  channelPrefsPatch,
  displayPatch,
  generalPatch,
  locatePatch,
  mapPatch,
  pageChannelPrefs,
  prefsActions,
  startupSpanOf,
  useChannelPrefs,
} from "./prefs.ts"

/** A mirror and a mock engine whose store already holds `channel_prefs`. */
async function setup(view?: Partial<ConfigView>) {
  const engine = new MockEngine()
  const mirror = new ConfigMirror(() => null)
  mirror.receiveView(await engine.config({ type: "get" }))
  if (view?.channel_prefs) {
    for (const [nslc, prefs] of Object.entries(view.channel_prefs)) {
      mirror.receiveView(
        await engine.config({ type: "channel_prefs_set", nslc, ...prefs })
      )
    }
  }
  return { engine, mirror, actions: prefsActions(engine, mirror) }
}

const DB = { mode: "manual", min: -10, max: 60 } as const

describe("reading", () => {
  it("useSection gives the engine's locate and display; useChannelPrefs keys channels as the rows do", async () => {
    const { engine, mirror } = await setup({
      channel_prefs: {
        "TW.NACB..BHZ": { spectro_db: DB, spectro_window_s: 4 },
        "IU.TATO.00.BHZ": { spectro_window_s: 8 },
      },
    })
    // The store keys an empty location as `--`; the page keys it `..`.
    expect(Object.keys(mirror.getState().view.channel_prefs).sort()).toEqual([
      "IU.TATO.00.BHZ",
      "TW.NACB.--.BHZ",
    ])
    const Probe = () => {
      const locate = useSection("locate", mirror)
      const display = useSection("display", mirror)
      const { channelSpectroDb, channelSpectroWindowS } =
        useChannelPrefs(mirror)
      const db = channelSpectroDb["TW.NACB..BHZ"]
      return [
        locate.model,
        String(locate.station_terms),
        display.spectro_palette,
        Object.keys(channelSpectroDb).join(","),
        db ? `${db.mode}:${db.min}:${db.max}` : "-",
        Object.entries(channelSpectroWindowS)
          .map(([nslc, s]) => `${nslc}=${s}`)
          .join(","),
      ].join(" ")
    }
    expect(renderToString(createElement(Probe))).toBe(
      "taiwan_h14_1d true inferno TW.NACB..BHZ manual:-10:60 " +
        "TW.NACB..BHZ=4,IU.TATO.00.BHZ=8"
    )
    // A change made in another window reaches this one.
    await engine.config({
      type: "set",
      section: "locate",
      patch: { model: "tw_ps_h14", station_terms: false },
    })
    mirror.receiveView(await engine.config({ type: "get" }))
    expect(renderToString(createElement(Probe))).toMatch(
      /^tw_ps_h14 false inferno /
    )
  })

  it("the page-keyed maps keep their identity until the section changes", async () => {
    const { mirror, actions } = await setup({
      channel_prefs: { "TW.NACB..BHZ": { spectro_window_s: 4 } },
    })
    const first = pageChannelPrefs(mirror.getState().view.channel_prefs)
    await actions.setDisplay({ spectro_palette: "viridis" })
    const kept = pageChannelPrefs(mirror.getState().view.channel_prefs)
    expect(kept).toBe(first)
    await actions.setChannelPrefs("TW.NACB..BHZ", { spectro_window_s: 8 })
    const changed = pageChannelPrefs(mirror.getState().view.channel_prefs)
    expect(changed).not.toBe(first)
    expect(changed.channelSpectroWindowS).toEqual({ "TW.NACB..BHZ": 8 })
  })

  it("the startup span waits for the engine's first view", () => {
    const view = defaultConfigView()
    const state = (ready: boolean) =>
      ({
        ready,
        view: {
          ...view,
          display: { ...view.display, startup_span_s: 1800 },
        },
        statuses: [],
        status: null,
        responses: null,
      }) satisfies ConfigState
    expect(startupSpanOf(state(false))).toBeNull()
    expect(startupSpanOf(state(true))).toBe(1800)
  })
})

describe("patches", () => {
  const view = defaultConfigView()

  it("locate: only what changes", () => {
    expect(locatePatch(view.locate, { model: "taiwan_h14_1d" })).toBeNull()
    expect(
      locatePatch(view.locate, { model: "tw_ps_h14", station_terms: true })
    ).toEqual({ model: "tw_ps_h14" })
    expect(locatePatch(view.locate, { station_terms: false })).toEqual({
      station_terms: false,
    })
  })

  it("display: normalised as the page always did, only what changes", () => {
    const display = view.display
    expect(displayPatch(display, { pick_display: "all" })).toBeNull()
    expect(displayPatch(display, { pick_display: "current" })).toEqual({
      pick_display: "current",
    })
    // Row height 48–360 px, rounded; null fits the rows.
    expect(displayPatch(display, { row_height_px: 999.4 })).toEqual({
      row_height_px: 360,
    })
    expect(displayPatch(display, { row_height_px: 10 })).toEqual({
      row_height_px: 48,
    })
    expect(displayPatch(display, { row_height_px: Number.NaN })).toBeNull()
    expect(
      displayPatch({ ...display, row_height_px: 96 }, { row_height_px: null })
    ).toEqual({ row_height_px: null })
    // The startup span: the page's clamp, then the engine's one day.
    expect(displayPatch(display, { startup_span_s: 0.1 })).toEqual({
      startup_span_s: 0.5,
    })
    expect(displayPatch(display, { startup_span_s: 2 * 86_400 })).toEqual({
      startup_span_s: 86_400,
    })
    expect(displayPatch(display, { startup_span_s: 600 })).toBeNull()
    // A broken range keeps the current bounds; equal values change nothing.
    expect(
      displayPatch(display, {
        spectro_db: { mode: "manual", min: 50, max: 10 },
      })
    ).toEqual({ spectro_db: { mode: "manual", min: 0, max: 100 } })
    expect(
      displayPatch(display, { spectro_db: { mode: "auto", min: 0, max: 100 } })
    ).toBeNull()
    expect(displayPatch(display, { spectro_window_s: 100 })).toEqual({
      spectro_window_s: 64,
    })
    expect(displayPatch(display, { spectro_window_s: -1 })).toBeNull()
    expect(displayPatch(display, { spectro_palette: "inferno" })).toBeNull()
    // The density, as given; compact is the default.
    expect(displayPatch(display, { density: "compact" })).toBeNull()
    expect(displayPatch(display, { density: "spacious" })).toEqual({
      density: "spacious",
    })
    expect(
      displayPatch(
        { ...display, density: "standard" },
        { density: "compact", pick_display: "all" }
      )
    ).toEqual({ density: "compact" })
  })

  it("channel_prefs: against the channel's override, else the global value", () => {
    const withOverride = {
      display: view.display,
      channel_prefs: { "TW.NACB.--.BHZ": { spectro_db: DB } },
    }
    // A partial range takes the override's bounds…
    expect(
      channelPrefsPatch(withOverride, "TW.NACB..BHZ", {
        spectro_db: { mode: "auto", min: Number.NaN, max: Number.NaN },
      })
    ).toEqual({ spectro_db: { mode: "auto", min: -10, max: 60 } })
    // …or, without one, the global range's.
    expect(
      channelPrefsPatch(view, "TW.NACB..BHZ", {
        spectro_db: { mode: "manual", min: Number.NaN, max: 50 },
      })
    ).toEqual({ spectro_db: { mode: "manual", min: 0, max: 50 } })
    expect(
      channelPrefsPatch(withOverride, "TW.NACB..BHZ", { spectro_db: DB })
    ).toBeNull()
    // Clearing what is not set changes nothing.
    expect(
      channelPrefsPatch(withOverride, "TW.NACB..BHZ", {
        spectro_db: null,
        spectro_window_s: null,
      })
    ).toEqual({ spectro_db: null })
    expect(
      channelPrefsPatch(view, "TW.NACB..BHZ", { spectro_window_s: 0.1 })
    ).toEqual({ spectro_window_s: 0.25 })
    expect(
      channelPrefsPatch(view, "not a channel", { spectro_window_s: 2 })
    ).toBeNull()
  })
})

describe("general and map (docs/STATE.md P18)", () => {
  it("patches hold only what changes", () => {
    const view = defaultConfigView()
    expect(generalPatch(view.general, { theme: "dark" })).toBeNull()
    expect(generalPatch(view.general, {})).toBeNull()
    expect(
      generalPatch(view.general, { theme: "light", locale: "zh-TW" })
    ).toEqual({ theme: "light" })
    expect(mapPatch(view.map, { show_labels: true })).toBeNull()
    expect(mapPatch(view.map, { base: "terrain", show_catalog: true })).toEqual(
      { base: "terrain" }
    )
  })

  it("setGeneral and setMap send one set of what changes", async () => {
    const { engine, mirror, actions } = await setup()
    await actions.setGeneral({ theme: "light", run_in_background: true })
    await actions.setGeneral({ theme: "light" })
    await actions.setGeneral({ hardware_acceleration: false })
    await actions.setMap({ show_circles: false, base: "standard" })
    expect(engine.configCommands.slice(1)).toEqual([
      { type: "set", section: "general", patch: { theme: "light" } },
      {
        type: "set",
        section: "general",
        patch: { hardware_acceleration: false },
      },
      { type: "set", section: "map", patch: { show_circles: false } },
    ])
    const held = mirror.getState().view
    expect(held.general).toMatchObject({
      theme: "light",
      hardware_acceleration: false,
    })
    expect(held.map.show_circles).toBe(false)
  })
})

describe("writing", () => {
  it("each writer sends one command of what changes, and the mirror holds the reply", async () => {
    const { engine, mirror, actions } = await setup()
    await actions.setLocate({ model: "tw_ps_h14", station_terms: true })
    await actions.setDisplay({ row_height_px: 120, spectro_palette: "inferno" })
    await actions.setDisplay({ row_height_px: 120 })
    await actions.setChannelPrefs("TW.NACB..BHZ", { spectro_window_s: 4 })
    await actions.setChannelPrefs("TW.NACB..BHZ", { spectro_window_s: 4 })
    expect(engine.configCommands.slice(1)).toEqual([
      { type: "set", section: "locate", patch: { model: "tw_ps_h14" } },
      { type: "set", section: "display", patch: { row_height_px: 120 } },
      {
        type: "channel_prefs_set",
        nslc: "TW.NACB..BHZ",
        spectro_window_s: 4,
      },
    ])
    const held = mirror.getState().view
    expect(held.locate.model).toBe("tw_ps_h14")
    expect(held.display.row_height_px).toBe(120)
    expect(held.channel_prefs).toEqual({
      "TW.NACB.--.BHZ": { spectro_window_s: 4 },
    })
  })

  it("clearing the overrides clears every channel, with both fields", async () => {
    const { engine, mirror, actions } = await setup({
      channel_prefs: {
        "TW.NACB..BHZ": { spectro_db: DB, spectro_window_s: 4 },
        "IU.TATO.00.BHZ": { spectro_window_s: 8 },
      },
    })
    const before = engine.configCommands.length
    await actions.clearChannelPrefs()
    const sent = engine.configCommands
      .slice(before)
      .sort((a, b) =>
        "nslc" in a && "nslc" in b ? a.nslc.localeCompare(b.nslc) : 0
      )
    expect(sent).toEqual([
      {
        type: "channel_prefs_set",
        nslc: "IU.TATO.00.BHZ",
        spectro_db: null,
        spectro_window_s: null,
      },
      {
        type: "channel_prefs_set",
        nslc: "TW.NACB.--.BHZ",
        spectro_db: null,
        spectro_window_s: null,
      },
    ])
    expect(mirror.getState().view.channel_prefs).toEqual({})
  })

  it("a refused write resolves and leaves the view as it was", async () => {
    const { engine, mirror, actions } = await setup()
    engine.config = () => Promise.reject(new Error("invalid settings"))
    const held = mirror.getState().view
    await expect(
      actions.setDisplay({ spectro_palette: "viridis" })
    ).resolves.toBeUndefined()
    expect(mirror.getState().view).toBe(held)
  })
})

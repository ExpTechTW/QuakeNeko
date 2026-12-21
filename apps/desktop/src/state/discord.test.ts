import { expect, it } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type WebhookConfig,
} from "@/engine/client.ts"
import { ConfigMirror, configActions } from "./config.ts"
import {
  canAddWebhook,
  discordErrors,
  errorText,
  localDiscordErrors,
  magnitudeText,
  mergeDiscordErrors,
  newRow,
  parseMagnitude,
  rowOf,
  rowsOf,
  saveWebhooks,
  sameWebhooks,
  settingsProblems,
  syncRows,
  testTarget,
  webhooksPatch,
  type WebhookDraft,
} from "./discord.ts"

const TOKEN = "Zx9-SECRET_token"

function url(id: number, token = TOKEN): string {
  return `https://discord.com/api/webhooks/${id}/${token}`
}

function hook(id: number, patch: Partial<WebhookConfig> = {}): WebhookConfig {
  return {
    label: `hook ${id}`,
    url: url(id),
    enabled: true,
    min_magnitude: 3,
    ...patch,
  }
}

/** Row keys `r0`, `r1`, … in order. */
function keys() {
  let n = 0
  return () => `r${n++}`
}

function engineWith(webhooks: WebhookConfig[] = []) {
  const engine = new MockEngine()
  engine.discordTestDelayMs = 0
  const mirror = new ConfigMirror(() => null)
  const actions = configActions(engine, mirror)
  return {
    engine,
    mirror,
    actions,
    ready: actions.set("discord", { webhooks }),
  }
}

it("shows thresholds with a decimal and reads only numbers back", () => {
  expect(magnitudeText(3)).toBe("3.0")
  expect(magnitudeText(-1)).toBe("-1.0")
  expect(magnitudeText(2.75)).toBe("2.75")
  expect(parseMagnitude(" 4.5 ")).toBe(4.5)
  expect(parseMagnitude("-2")).toBe(-2)
  expect(parseMagnitude("")).toBeNull()
  expect(parseMagnitude("abc")).toBeNull()
  expect(parseMagnitude("Infinity")).toBeNull()
})

it("a new row has the engine's defaults; the list stops at the engine's maximum", () => {
  const row = newRow("x")
  expect(row).toEqual({
    id: "x",
    label: "",
    url: "",
    enabled: true,
    magnitude: "3.0",
    saved: null,
  })
  const max = defaultConfigView().limits.discord.max_webhooks
  expect(max).toBe(5)
  expect(canAddWebhook([1, 2, 3, 4], max)).toBe(true)
  expect(canAddWebhook([1, 2, 3, 4, 5], max)).toBe(false)
  expect(canAddWebhook([1, 2, 3, 4, 5, 6], max)).toBe(false)
  const rows = rowsOf([hook(1), hook(2, { min_magnitude: 4.25 })], keys())
  expect(rows.map((r) => [r.id, r.magnitude, r.saved?.url])).toEqual([
    ["r0", "3.0", url(1)],
    ["r1", "4.25", url(2)],
  ])
})

it("builds the webhooks list: trimmed, unstarted rows left out, held rows as stored", () => {
  const saved = rowOf(hook(1), "a")
  const rows: WebhookDraft[] = [
    { ...saved, label: "  主頻道 ", url: ` ${url(1)} `, magnitude: "4" },
    { ...newRow("b"), label: "only a name" },
    { ...newRow("c"), url: url(3), enabled: false, magnitude: "2.5" },
    { ...rowOf(hook(4), "d"), url: "typo", magnitude: "5" },
    { ...rowOf(hook(5), "e"), magnitude: "nope" },
    { ...newRow("f"), url: url(6), magnitude: "" },
  ]
  const all = webhooksPatch(rows)
  expect(all.ids).toEqual(["a", "c", "d", "e"])
  expect(all.webhooks).toEqual([
    { label: "主頻道", url: url(1), enabled: true, min_magnitude: 4 },
    { label: "", url: url(3), enabled: false, min_magnitude: 2.5 },
    { label: "hook 4", url: "typo", enabled: true, min_magnitude: 5 },
    // Not a number: what the store holds.
    hook(5),
  ])
  // Held: the stored webhook, or nothing for one never saved.
  const held = webhooksPatch(rows, new Set(["c", "d"]))
  expect(held.ids).toEqual(["a", "d", "e"])
  expect(held.webhooks[1]).toEqual(hook(4))
  expect(
    sameWebhooks(held.webhooks, [all.webhooks[0]!, hook(4), hook(5)])
  ).toBe(true)
  expect(sameWebhooks([hook(1)], [hook(1, { enabled: false })])).toBe(false)
  expect(sameWebhooks([hook(1)], [])).toBe(false)
})

it("reads the problems of a refused set by path, whatever their text holds", () => {
  const text =
    "invalid settings: discord.webhooks[1].url: must be a Discord webhook URL, https://discord.com/api/webhooks/{id}/{token} (discordapp.com and the ptb. and canary. hosts too); " +
    "discord.webhooks[2].url: webhook …/webhooks/7/**** is listed twice; " +
    "discord.webhooks: at most 5 webhooks, got 6; discord: data must be an object"
  expect(settingsProblems(text, "discord")).toEqual([
    {
      path: "webhooks[1].url",
      message:
        "must be a Discord webhook URL, https://discord.com/api/webhooks/{id}/{token} (discordapp.com and the ptb. and canary. hosts too)",
    },
    {
      path: "webhooks[2].url",
      message: "webhook …/webhooks/7/**** is listed twice",
    },
    { path: "webhooks", message: "at most 5 webhooks, got 6" },
    { path: null, message: "data must be an object" },
  ])
  // The mock rejects with an Error, Tauri with the string.
  expect(
    settingsProblems(
      new Error(
        'invalid settings: discord.update_mode: must be "new" or "edit"'
      ),
      "discord"
    )
  ).toEqual([{ path: "update_mode", message: 'must be "new" or "edit"' }])
  expect(settingsProblems("the store is busy", "discord")).toEqual([
    { path: null, message: "the store is busy" },
  ])
  expect(errorText(new Error("x"))).toBe("x")
  expect(errorText("y")).toBe("y")
})

it("places each problem at the row and field its path names", () => {
  const sent = {
    webhooks: [hook(1), hook(2), hook(2, { url: url(2, "other") }), hook(9)],
    ids: ["a", "b", "c", "d"],
  }
  const errors = discordErrors(
    [
      {
        path: "webhooks[0].label",
        message: "must be at most 100 characters, got 101",
      },
      {
        path: "webhooks[1].min_magnitude",
        message: "must be between -5 and 10, got 11",
      },
      // A duplicate told by the engine's wording…
      {
        path: "webhooks[1].url",
        message: "webhook …/webhooks/2/**** is listed twice",
      },
      // …or by an earlier entry with the same webhook id.
      { path: "webhooks[2].url", message: "something new" },
      { path: "webhooks[3].url", message: "must be a Discord webhook URL" },
      { path: "webhooks[3].url", message: "a second problem keeps the first" },
      { path: "webhooks[7].url", message: "no such row" },
      { path: "image_theme", message: 'must be "dark" or "light"' },
      { path: "webhooks", message: "at most 5 webhooks, got 6" },
      { path: null, message: "the store is busy" },
    ],
    sent
  )
  expect(errors.rows).toEqual({
    a: {
      label: {
        kind: "label",
        detail: "must be at most 100 characters, got 101",
      },
    },
    b: {
      min_magnitude: {
        kind: "magnitude",
        detail: "must be between -5 and 10, got 11",
      },
      url: {
        kind: "duplicate",
        detail: "webhook …/webhooks/2/**** is listed twice",
      },
    },
    c: { url: { kind: "duplicate", detail: "something new" } },
    d: { url: { kind: "url", detail: "must be a Discord webhook URL" } },
  })
  // Two equal URLs that are not webhook URLs are not duplicates.
  const twice = discordErrors(
    [{ path: "webhooks[1].url", message: "must be a Discord webhook URL" }],
    {
      webhooks: [
        hook(1, { url: "https://x.example/a" }),
        hook(2, { url: "https://x.example/a" }),
      ],
      ids: ["a", "b"],
    }
  )
  expect(twice.rows.b?.url?.kind).toBe("url")
  expect(errors.options).toEqual({ image_theme: 'must be "dark" or "light"' })
  expect(errors.other).toEqual([
    "webhooks[7].url: no such row",
    "webhooks: at most 5 webhooks, got 6",
    "the store is busy",
  ])
})

it("checks the typed threshold before anything is sent, and merges both kinds of errors", () => {
  const rows = [
    { ...newRow("a"), url: url(1), magnitude: "x" },
    { ...newRow("b"), magnitude: "x" },
  ]
  const local = localDiscordErrors(rows)
  // A row not started yet is not judged.
  expect(local.rows).toEqual({
    a: { min_magnitude: { kind: "magnitude", detail: "" } },
  })
  const merged = mergeDiscordErrors(local, {
    rows: {
      a: {
        min_magnitude: { kind: "magnitude", detail: "engine" },
        url: { kind: "url", detail: "engine" },
      },
    },
    options: { update_mode: "bad" },
    other: ["x"],
  })
  expect(merged.rows.a).toEqual({
    min_magnitude: { kind: "magnitude", detail: "" },
    url: { kind: "url", detail: "engine" },
  })
  expect(merged.options).toEqual({ update_mode: "bad" })
  expect(merged.other).toEqual(["x"])
})

it("follows the store: its own save keeps the drafts, another window's change replaces them", () => {
  const a = rowOf(hook(1), "a")
  const rows: WebhookDraft[] = [
    a,
    { ...newRow("b"), url: ` ${url(2)}`, label: " new " },
    newRow("c"),
  ]
  // Nothing changed.
  expect(syncRows(rows, [hook(1)], null)).toBe(rows)

  // The page's own save came back (trimmed): the rows hold it, as typed.
  const sent = webhooksPatch(rows)
  const own = syncRows(rows, sent.webhooks, sent)
  expect(own.map((r) => r.id)).toEqual(["a", "b", "c"])
  expect(own[0]).toBe(a)
  expect(own[1]).toMatchObject({
    url: ` ${url(2)}`,
    label: " new ",
    saved: { url: url(2), label: "new" },
  })
  expect(own[2]?.saved).toBeNull()

  // Another window: the stored list, keys kept in order, then rows not saved.
  const other = syncRows(own, [hook(5), hook(6), hook(7)], sent, keys())
  expect(other.map((r) => [r.id, r.url, r.saved?.url ?? null])).toEqual([
    ["a", url(5), url(5)],
    ["b", url(6), url(6)],
    ["r0", url(7), url(7)],
    ["c", "", null],
  ])
})

it("saves the list, and a refused row keeps its draft while the rest still saves", async () => {
  const { engine, mirror, actions, ready } = engineWith([hook(1)])
  await ready
  const stored = () => mirror.getState().view.discord.webhooks
  const send = (webhooks: WebhookConfig[]) =>
    actions.set("discord", { webhooks })
  const sentLists: string[][] = []
  const onSend = (patch: { ids: string[] }) => sentLists.push(patch.ids)

  // Nothing changed: nothing is sent.
  const rows0 = rowsOf(stored(), keys())
  expect(await saveWebhooks(rows0, stored, send, onSend)).toEqual({
    rows: {},
    options: {},
    other: [],
  })
  expect(sentLists).toEqual([])

  // Row 0 is switched off; row 1 has a URL that is not Discord's.
  const rows1: WebhookDraft[] = [
    { ...rows0[0]!, enabled: false },
    { ...newRow("bad"), url: "https://example.com/hook" },
    { ...newRow("good"), url: url(2), magnitude: "4.5" },
  ]
  const errors = await saveWebhooks(rows1, stored, send, onSend)
  expect(Object.keys(errors.rows)).toEqual(["bad"])
  expect(errors.rows.bad?.url?.kind).toBe("url")
  expect(JSON.stringify(errors)).not.toContain(TOKEN)
  expect(sentLists).toEqual([
    ["r0", "bad", "good"],
    ["r0", "good"],
  ])
  expect(stored()).toEqual([
    { ...hook(1), enabled: false },
    { label: "", url: url(2), enabled: true, min_magnitude: 4.5 },
  ])

  // A threshold that is not a number is never sent.
  const rows2: WebhookDraft[] = [
    { ...rowOf(stored()[0]!, "r0"), magnitude: "?" },
    rowOf(stored()[1]!, "r1"),
  ]
  const before = engine.configCommands.length
  const local = await saveWebhooks(rows2, stored, send, onSend)
  expect(local.rows.r0?.min_magnitude?.kind).toBe("magnitude")
  expect(engine.configCommands.length).toBe(before)

  // The duplicate is placed at the row the engine names.
  const dup: WebhookDraft[] = [
    ...rowsOf(stored(), keys()),
    { ...newRow("again"), url: url(2, "other-token") },
  ]
  const duplicate = await saveWebhooks(dup, stored, send, onSend)
  expect(duplicate.rows.again?.url?.kind).toBe("duplicate")
})

it("tests a saved webhook by index and a typed one by URL; the mock answers as the engine", async () => {
  const { engine, actions, ready } = engineWith([
    hook(1, { url: url(1, "ok") }),
    hook(2),
  ])
  await ready
  const stored = engine.storeSnapshot().view.discord.webhooks
  expect(testTarget({ url: ` ${url(1, "ok")} ` }, stored)).toEqual({ index: 0 })
  expect(testTarget({ url: url(3, "ok") }, stored)).toEqual({
    url: url(3, "ok"),
  })
  expect(testTarget({ url: "  " }, stored)).toBeNull()

  await expect(actions.discordTest({ index: 0 })).resolves.toMatchObject({
    discord: { webhooks: [{ url: url(1, "ok") }, { url: url(2) }] },
  })
  await expect(actions.discordTest({ url: url(3, "ok") })).resolves.toBeTruthy()
  const refused = await actions.discordTest({ index: 1 }).catch(errorText)
  expect(refused).toBe(
    "Discord answered 401 Invalid Webhook Token for webhook …/webhooks/2/****: it does not exist or the URL is wrong"
  )
  expect(refused).not.toContain(TOKEN)
  await expect(actions.discordTest({ index: 5 })).rejects.toThrow(
    "there is no webhook 5; 2 webhook(s) are saved"
  )
  await expect(
    actions.discordTest({ url: "https://example.com/x" })
  ).rejects.toThrow("the webhook URL must be a Discord webhook URL")
  expect(
    engine.configCommands.filter((cmd) => cmd.type === "discord_test")
  ).toHaveLength(5)
})

import { expect, it } from "vitest"

import {
  checkDiscordSettings,
  defaultDiscordLimits,
  defaultDiscordSettings,
  maskWebhookUrl,
  parseWebhookUrl,
  WEBHOOK_URL_RULE,
} from "./discord.ts"

// The engine's rules (crates/qn-engine/src/discord/settings.rs), which the
// MockEngine applies: the same cases as its tests.

const TOKEN = "s3cr3t-TOKEN_value"
const LIMITS = defaultDiscordLimits()

function url(host: string, id = "123456789012345678"): string {
  return `https://${host}/api/webhooks/${id}/${TOKEN}`
}

it("accepts every Discord host and nothing else", () => {
  for (const host of [
    "discord.com",
    "ptb.discord.com",
    "canary.discord.com",
    "discordapp.com",
    "ptb.discordapp.com",
    "canary.discordapp.com",
    "Discord.com",
  ]) {
    expect(parseWebhookUrl(url(host))).toEqual({
      id: "123456789012345678",
      token: TOKEN,
    })
  }
  for (const bad of [
    "",
    `http://discord.com/api/webhooks/1/${TOKEN}`,
    `https://discord.com.evil.example/api/webhooks/1/${TOKEN}`,
    `https://discord.com:443/api/webhooks/1/${TOKEN}`,
    `https://user@discord.com/api/webhooks/1/${TOKEN}`,
    `https://discord.com/api/v10/webhooks/1/${TOKEN}`,
    `https://discord.com/api/webhooks/1/${TOKEN}/`,
    `https://discord.com/api/webhooks/1/${TOKEN}?wait=true`,
    `https://discord.com/api/webhooks/abc/${TOKEN}`,
    "https://discord.com/api/webhooks/1/",
    ` https://discord.com/api/webhooks/1/${TOKEN}`,
  ]) {
    expect(parseWebhookUrl(bad)).toBeNull()
  }
})

it("masks never show the token", () => {
  expect(maskWebhookUrl(` ${url("discord.com")} `)).toBe(
    "…/webhooks/123456789012345678/****"
  )
  expect(maskWebhookUrl(`https://x.example/${TOKEN}`)).toBe("…/webhooks/****")
})

it("a new store has no webhooks, new reports and the dark image", () => {
  expect(defaultDiscordSettings()).toEqual({
    webhooks: [],
    update_mode: "new",
    image_theme: "dark",
  })
  expect(LIMITS).toEqual({
    max_webhooks: 5,
    min_magnitude: [-5, 10],
    max_label_chars: 100,
  })
})

it("fills the defaults and trims, as the engine stores a section", () => {
  expect(
    checkDiscordSettings(
      { webhooks: [{ url: ` ${url("discord.com")} `, label: " 主頻道 " }] },
      LIMITS
    )
  ).toEqual({
    settings: {
      webhooks: [
        {
          label: "主頻道",
          url: url("discord.com"),
          enabled: true,
          min_magnitude: 3,
        },
      ],
      update_mode: "new",
      image_theme: "dark",
    },
  })
})

it("names each broken rule by path, never with the token", () => {
  const good = { url: url("discord.com") }
  const issues = (data: Record<string, unknown>) => {
    const checked = checkDiscordSettings(data, LIMITS)
    return "issues" in checked ? checked.issues : []
  }
  const bad = issues({
    webhooks: [
      good,
      {
        label: "x".repeat(101),
        url: `https://example.com/${TOKEN}`,
        min_magnitude: Number.NaN,
      },
      { ...good, min_magnitude: 10.5 },
    ],
  })
  expect(bad.map((issue) => issue.path)).toEqual([
    "webhooks[1].url",
    "webhooks[1].label",
    "webhooks[1].min_magnitude",
    "webhooks[2].url",
    "webhooks[2].min_magnitude",
  ])
  expect(bad[0]?.message).toBe(WEBHOOK_URL_RULE)
  expect(bad[3]?.message).toBe(
    "webhook …/webhooks/123456789012345678/**** is listed twice"
  )
  expect(JSON.stringify(bad)).not.toContain(TOKEN)

  const six = Array.from({ length: 6 }, (_, i) => ({
    url: url("discord.com", String(i + 1)),
  }))
  expect(issues({ webhooks: six })).toEqual([
    { path: "webhooks", message: "at most 5 webhooks, got 6" },
  ])
  // Types first: their messages never repeat a value.
  expect(
    issues({
      webhooks: [{ url: 5, min_magnitude: url("discord.com") }, "x"],
      update_mode: url("discord.com"),
      image_theme: "sepia",
    })
  ).toEqual([
    { path: "webhooks[0].url", message: "must be a string" },
    { path: "webhooks[0].min_magnitude", message: "must be a number" },
    { path: "webhooks[1]", message: "must be an object" },
    { path: "update_mode", message: 'must be "new" or "edit"' },
    { path: "image_theme", message: 'must be "dark" or "light"' },
  ])
  expect(issues({ webhooks: url("discord.com") })).toEqual([
    { path: "webhooks", message: "must be a list" },
  ])
})

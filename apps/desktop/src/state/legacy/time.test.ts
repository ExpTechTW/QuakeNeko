import { expect, it } from "vitest"

import { defaultConfigView } from "@/engine/client.ts"
import type { KeyValueStore } from "../workspace.ts"
import { LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, { NTP_HOST_KEY, readNtpHost } from "./time.section.ts"

function storageWith(text: string | null): KeyValueStore {
  return {
    getItem: (key) => (key === NTP_HOST_KEY ? text : null),
    setItem: () => {},
  }
}

it("is found by the loader and imports ntp.server trimmed", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  expect(
    legacyImportOf(
      defaultConfigView(),
      LEGACY_SECTIONS,
      storageWith("  ntp.example:1123  ")
    )
  ).toContainEqual({ section: "time", data: { ntp_server: "ntp.example:1123" } })
  expect(section.collect(storageWith("[::1]:123"))).toEqual({
    ntp_server: "[::1]:123",
  })
})

it("imports the built-in server when nothing usable was saved", () => {
  for (const text of [null, "", "   ", "time host", "udp://ntp.example"]) {
    expect(readNtpHost(storageWith(text))).toBeNull()
    expect(section.collect(storageWith(text))).toEqual({ ntp_server: null })
  }
  expect(section.collect(null)).toEqual({ ntp_server: null })
  const throwing: KeyValueStore = {
    getItem: () => {
      throw new Error("blocked")
    },
    setItem: () => {},
  }
  expect(readNtpHost(throwing)).toBeNull()
})

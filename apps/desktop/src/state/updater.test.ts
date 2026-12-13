import { describe, expect, test } from "vitest"

import { versionLabel } from "./updater.ts"

describe("versionLabel", () => {
  test("drops trailing zero patch on releases", () => {
    expect(versionLabel("26.1.0")).toBe("26.1")
    expect(versionLabel("27.3.0")).toBe("27.3")
  })

  test("keeps non-zero patch on patch releases", () => {
    expect(versionLabel("26.1.2")).toBe("26.1.2")
  })

  test("returns snapshot label only for pre-releases", () => {
    expect(versionLabel("26.1.0-26w50a")).toBe("26w50a")
    expect(versionLabel("26.2.0-26w52aa+build.7")).toBe("26w52aa")
  })

  test("passes non-semver strings through unchanged", () => {
    expect(versionLabel("26w50a")).toBe("26w50a")
    expect(versionLabel("dev")).toBe("dev")
  })
})

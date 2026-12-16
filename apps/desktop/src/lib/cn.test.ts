import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { cn as packageCn } from "cn"
import { expect, it } from "vitest"

import { cn, UI_TEXT_SIZES } from "./cn.ts"

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)))

it("keeps a semantic size next to a text colour", () => {
  expect(cn("text-ui-sm text-muted-foreground")).toBe(
    "text-ui-sm text-muted-foreground"
  )
  expect(cn("text-micro", "text-dim")).toBe("text-micro text-dim")
  // A className on a component keeps the variant's colour (and, as with
  // `text-[11px]`, a later size drops an earlier `leading-*`).
  expect(cn("text-ui leading-none text-accent-foreground", "text-ui-sm")).toBe(
    "text-accent-foreground text-ui-sm"
  )
})

it("merges semantic sizes with each other and with other font sizes", () => {
  expect(cn("text-ui", "text-ui-sm")).toBe("text-ui-sm")
  expect(cn("text-[12px]", "text-micro")).toBe("text-micro")
  expect(cn("text-ui-lg", "text-xs")).toBe("text-xs")
  const quiet = (on: boolean) => on && "text-micro"
  expect(cn("text-ui", quiet(false), { "text-ui-lg": true })).toBe("text-ui-lg")
})

it("every bare cn import resolves here (vite.config.ts)", () => {
  // Vitest runs with the app's vite config, so the package specifier is this
  // module too.
  expect(packageCn).toBe(cn)
  expect(packageCn("text-ui-sm text-foreground")).toBe(
    "text-ui-sm text-foreground"
  )
})

it("knows every semantic size the stylesheet defines", () => {
  const css = readFileSync(join(SRC_ROOT, "index.css"), "utf8")
  const defined = [
    ...css.matchAll(/^\s*--text-([a-z0-9]+(?:-[a-z0-9]+)*):/gm),
  ].map((match) => match[1])
  expect([...UI_TEXT_SIZES].sort()).toEqual([...defined].sort())
})

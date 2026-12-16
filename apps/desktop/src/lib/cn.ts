import { createCn } from "cn/config"

/**
 * The semantic type sizes of `src/index.css` (`--text-ui-lg`, `--text-ui`,
 * `--text-ui-sm`, `--text-micro`, docs/UI_REDESIGN.md section 4), as the
 * class suffixes they give.
 */
export const UI_TEXT_SIZES = ["ui-lg", "ui", "ui-sm", "micro"] as const

/**
 * `cn` from the `cn` package, taught the semantic type sizes. Out of the box
 * it reads `text-ui-sm` as a text colour (any `text-*` it does not know is
 * one), so `cn("text-ui-sm text-muted-foreground")` dropped the size and a
 * `className="text-ui-sm"` on `Button` dropped the variant's colour. Here
 * they are font sizes, merged like `text-[11px]` was.
 *
 * `vite.config.ts` resolves the bare `"cn"` import to this module, so every
 * `import { cn } from "cn"` gets it without a change; the types stay the
 * package's (the same function).
 */
export const cn = createCn({
  extend: { classGroups: { "font-size": [{ text: [...UI_TEXT_SIZES] }] } },
})

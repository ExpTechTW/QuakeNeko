import { Tabs as TabsPrimitive } from "@base-ui/react/tabs"
import { cn } from "cn"

import { buttonVariants } from "./button.tsx"
import { FOCUS_RING } from "./focus-ring.ts"

/**
 * How a tab looks, by the strip it sits in. `bar` is the side panels' tab bar
 * (`--toolbar-h` tall) of xs buttons; its selected tab also takes the pressed
 * underline from `src/index.css`, through `data-slot="button"`. `nav` is the
 * Settings side nav (a control and 6 px), `pill` the manual window's
 * 歷史 │ 檔案 switch (a control less 2 px) and `underline` the event pane's
 * sub-tabs. Heights follow `--control-h`, text the density's type scale.
 */
const LOOKS = {
  bar: (active: boolean) =>
    buttonVariants({ variant: active ? "secondary" : "ghost", size: "xs" }),
  nav: (active: boolean) =>
    cn(
      "flex h-[calc(var(--control-h)+6px)] items-center gap-2 rounded-[3px] px-2 text-left text-ui transition-colors",
      active
        ? "bg-secondary font-medium text-foreground"
        : "text-muted-foreground hover:bg-raised hover:text-foreground"
    ),
  pill: (active: boolean) =>
    cn(
      "inline-flex h-[calc(var(--control-h)-2px)] items-center gap-1 rounded-[2px] px-2 text-ui-sm font-medium transition-colors",
      active
        ? "bg-panel text-foreground shadow-xs"
        : "text-muted-foreground hover:text-foreground"
    ),
  underline: (active: boolean) =>
    cn(
      "relative flex items-center gap-1 border-b-2 px-1.5 text-ui-sm font-medium transition-colors",
      active
        ? "border-accent text-foreground"
        : "border-transparent text-muted-foreground hover:text-foreground"
    ),
} as const

type TabLook = keyof typeof LOOKS

/**
 * Tabs: a `tablist` of `tab`s and the `tabpanel` they show. Arrow keys move
 * between the tabs (left/right, or up/down when `orientation="vertical"`) and
 * select the one they land on; Tab enters the list on the selected tab and
 * leaves it. `value` is the selected tab's value. Render the selected tab's
 * panel; a panel that keeps its content while hidden passes `keepMounted`.
 */
function Tabs(props: TabsPrimitive.Root.Props) {
  return <TabsPrimitive.Root data-slot="tabs" {...props} />
}

/**
 * The strip of tabs. Only tabs go in it: other buttons of the same bar sit
 * beside it. `className` sets its layout.
 */
function TabsList({
  activateOnFocus = true,
  ...props
}: TabsPrimitive.List.Props) {
  return <TabsPrimitive.List activateOnFocus={activateOnFocus} {...props} />
}

/**
 * One tab, in the strip's `look`, with the focus ring (`bar` has it from the
 * button look). `className` adds to the look.
 */
function TabsTab({
  look,
  className,
  ...props
}: Omit<TabsPrimitive.Tab.Props, "className"> & {
  look: TabLook
  className?: string
}) {
  return (
    <TabsPrimitive.Tab
      data-slot={look === "bar" ? "button" : "tab"}
      className={(state) =>
        cn(LOOKS[look](state.active), FOCUS_RING, className)
      }
      {...props}
    />
  )
}

/** The content of the tab with the same `value`. */
function TabsPanel(props: TabsPrimitive.Panel.Props) {
  return <TabsPrimitive.Panel data-slot="tabpanel" {...props} />
}

export { Tabs, TabsList, TabsPanel, TabsTab, type TabLook }

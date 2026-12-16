import { Button as ButtonPrimitive } from "@base-ui/react/button"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "cn"

import { FOCUS_RING } from "./focus-ring.ts"

/**
 * Every size is one control height, `--control-h` (22, 26 or 32 px by
 * density, `src/index.css`); text is `text-ui` and a bare icon is as tall as
 * the text.
 */
const buttonVariants = cva(
  [
    "group/button inline-flex shrink-0 items-center justify-center rounded-[3px] border border-transparent bg-clip-padding text-ui leading-none font-medium whitespace-nowrap transition-colors duration-[120ms] outline-none select-none disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-(--ui-font)",
    FOCUS_RING,
  ],
  {
    variants: {
      variant: {
        default: "bg-accent text-accent-foreground hover:bg-accent/90",
        outline: "border-border bg-transparent hover:bg-raised",
        secondary: "bg-raised text-accent hover:bg-raised",
        ghost: "hover:bg-raised hover:text-foreground",
        destructive: "text-destructive hover:bg-raised",
        link: "text-accent underline-offset-2 hover:underline",
      },
      size: {
        default: "h-(--control-h) gap-1 px-2",
        xs: "h-(--control-h) gap-1 px-1.5",
        sm: "h-(--control-h) gap-1 px-2",
        lg: "h-(--control-h) gap-1 px-2.5",
        icon: "size-(--control-h)",
        "icon-xs": "size-(--control-h)",
        "icon-sm": "size-(--control-h)",
        "icon-lg": "size-(--control-h)",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
)

function Button({
  className,
  variant = "default",
  size = "default",
  ...props
}: ButtonPrimitive.Props & VariantProps<typeof buttonVariants>) {
  return (
    <ButtonPrimitive
      data-slot="button"
      className={cn(buttonVariants({ variant, size, className }))}
      {...props}
    />
  )
}

export { Button, buttonVariants }

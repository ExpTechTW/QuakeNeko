import { Input as InputPrimitive } from "@base-ui/react/input"
import { cn } from "cn"

import { FOCUS_RING } from "./focus-ring.ts"

function Input({ className, ...props }: InputPrimitive.Props) {
  return (
    <InputPrimitive
      data-slot="input"
      className={cn(
        "h-[22px] w-full min-w-0 rounded-[3px] border border-input bg-transparent px-2 text-[12px] outline-none placeholder:text-muted-foreground",
        FOCUS_RING,
        className
      )}
      {...props}
    />
  )
}

export { Input }

import { Input as InputPrimitive } from "@base-ui/react/input"
import { cn } from "cn"

function Input({
  className,
  ...props
}: InputPrimitive.Props) {
  return (
    <InputPrimitive
      data-slot="input"
      className={cn(
        "h-[22px] w-full min-w-0 rounded-[3px] border border-input bg-transparent px-2 text-[12px] outline-none placeholder:text-muted-foreground focus-visible:border-accent",
        className
      )}
      {...props}
    />
  )
}

export { Input }

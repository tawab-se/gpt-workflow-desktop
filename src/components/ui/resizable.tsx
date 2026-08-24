import * as React from "react";
import { Group, Panel, Separator } from "react-resizable-panels";

import { cn } from "@/lib/utils";

/**
 * Thin wrappers over `react-resizable-panels` v4, whose exports are `Group`,
 * `Panel`, and `Separator` — not the `PanelGroup`/`PanelResizeHandle` pair the
 * published shadcn block still targets. Renamed here so the call sites read
 * like the rest of the tree and one import moves if the library changes again.
 */
function ResizableGroup({
  className,
  ...props
}: React.ComponentProps<typeof Group>) {
  return (
    <Group
      data-slot="resizable-group"
      className={cn("flex h-full w-full", className)}
      {...props}
    />
  );
}

function ResizablePanel({
  className,
  ...props
}: React.ComponentProps<typeof Panel>) {
  return (
    <Panel
      data-slot="resizable-panel"
      className={cn("min-w-0", className)}
      {...props}
    />
  );
}

/**
 * A 1 px hairline with a wider invisible grab area, so the seam stays a line
 * (decision 17) while the target is still comfortable to hit.
 */
function ResizableHandle({
  className,
  ...props
}: React.ComponentProps<typeof Separator>) {
  return (
    <Separator
      data-slot="resizable-handle"
      className={cn(
        "bg-border relative w-px shrink-0 outline-none",
        "after:absolute after:inset-y-0 after:-left-1 after:w-2 after:content-['']",
        "hover:bg-primary/60 data-[state=drag]:bg-primary focus-visible:bg-primary transition-colors duration-100",
        className,
      )}
      {...props}
    />
  );
}

export { ResizableGroup, ResizableHandle, ResizablePanel };

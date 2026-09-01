import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import type { LucideIcon } from "lucide-react";

/**
 * An icon-only control whose label the app draws itself.
 *
 * The native `title` attribute looks like the cheap way to label an icon, and
 * it was used for most of them — but a native tooltip is painted by the
 * platform, cannot be styled, and stayed dark under the light theme.
 * WebKitGTK ignores `color-scheme` for it, so there is no way to correct it
 * from CSS: the label has to come from a surface this app owns.
 *
 * One `label` serves as both the tooltip text and the accessible name, so the
 * two cannot drift apart — the older pattern set `aria-label` and `title`
 * separately and they disagreed in several places.
 */
export function IconButton({
  icon: Icon,
  label,
  /** Shown under the label, for a keyboard shortcut. */
  hint,
  side = "bottom",
  disabled,
  className,
  iconClassName,
  onClick,
}: {
  icon: LucideIcon;
  label: string;
  hint?: string;
  side?: "top" | "right" | "bottom" | "left";
  disabled?: boolean;
  className?: string;
  iconClassName?: string;
  onClick: () => void;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className={cn(
            "text-muted-foreground hover:text-foreground size-7 shrink-0",
            className,
          )}
          aria-label={label}
          disabled={disabled}
          onClick={onClick}
        >
          <Icon className={cn("size-4", iconClassName)} strokeWidth={1.5} />
        </Button>
      </TooltipTrigger>
      <TooltipContent side={side}>
        {label}
        {hint && <span className="text-muted-foreground ml-1.5 font-mono">{hint}</span>}
      </TooltipContent>
    </Tooltip>
  );
}

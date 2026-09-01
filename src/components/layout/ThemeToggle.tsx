import { Check, Monitor, Moon, Sun } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ThemePreference } from "@/lib/theme";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * Switch the app between its light and dark palettes.
 *
 * A menu rather than a two-state toggle, because there are three answers and
 * the third one matters: someone whose desktop switches at sunset wants the app
 * to follow, and a bare toggle cannot express that. The icon shows what is
 * currently painted, so the control still reads at a glance.
 */
const OPTIONS: { value: ThemePreference; label: string; icon: typeof Sun }[] = [
  { value: "light", label: "Light", icon: Sun },
  { value: "dark", label: "Dark", icon: Moon },
  { value: "system", label: "Match the system", icon: Monitor },
];

export function ThemeToggle() {
  const theme = useLayoutStore((s) => s.theme);
  const resolvedTheme = useLayoutStore((s) => s.resolvedTheme);
  const setTheme = useLayoutStore((s) => s.setTheme);

  // What is painted, not what was chosen: on `system` the chosen icon would be
  // a monitor, which says nothing about which palette is on screen.
  const Icon = resolvedTheme === "light" ? Sun : Moon;
  const current = OPTIONS.find((option) => option.value === theme);

  return (
    <DropdownMenu>
      <Tooltip>
        <TooltipTrigger asChild>
          <DropdownMenuTrigger asChild>
            <Button
              variant="ghost"
              size="icon"
              className="text-muted-foreground hover:text-foreground size-7"
              aria-label={`Theme: ${current?.label ?? theme}`}
            >
              <Icon className="size-4" strokeWidth={1.5} />
            </Button>
          </DropdownMenuTrigger>
        </TooltipTrigger>
        <TooltipContent side="bottom">Theme</TooltipContent>
      </Tooltip>
      <DropdownMenuContent align="end" className="w-44">
        <DropdownMenuLabel>Theme</DropdownMenuLabel>
        {OPTIONS.map((option) => {
          const OptionIcon = option.icon;
          return (
            <DropdownMenuItem key={option.value} onSelect={() => setTheme(option.value)}>
              <OptionIcon className="size-3.5" strokeWidth={1.5} />
              <span className="min-w-0 flex-1">{option.label}</span>
              {option.value === theme && (
                <Check className="text-primary size-3.5 shrink-0" strokeWidth={1.5} />
              )}
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

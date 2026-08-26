import { Check } from "lucide-react";

import { cn } from "@/lib/utils";

/**
 * A minimal checkbox for bulk-selecting rail rows. Not the Radix primitive —
 * this is the only checkbox in the app, so a plain `role="checkbox"` button
 * styled to match the rail's other hand-rolled controls (the `…` triggers)
 * is a lighter footprint than pulling in a new dependency for one spot.
 */
export function RailRowCheckbox({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={label}
      onClick={(e) => {
        e.stopPropagation();
        onChange(!checked);
      }}
      className={cn(
        "grid size-4 shrink-0 cursor-pointer place-items-center rounded-sm border transition-colors",
        checked
          ? "bg-primary border-primary text-primary-foreground"
          : "border-border hover:border-muted-foreground bg-transparent",
      )}
    >
      {checked && <Check className="size-3" strokeWidth={2.5} />}
    </button>
  );
}

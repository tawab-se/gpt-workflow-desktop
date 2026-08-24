import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

import { cn } from "@/lib/utils";

/**
 * AGENTS.md section 20: "A view that can be empty and has no empty state is
 * incomplete." One component, so every empty view in the shell reads the same
 * and a later phase cannot invent a fifth style.
 */
interface EmptyStateProps {
  icon?: LucideIcon;
  title: string;
  description?: string;
  action?: ReactNode;
  className?: string;
}

export function EmptyState({
  icon: Icon,
  title,
  description,
  action,
  className,
}: EmptyStateProps) {
  return (
    <div
      className={cn(
        "flex h-full flex-col items-center justify-center gap-3 px-6 py-10 text-center",
        className,
      )}
    >
      {Icon && (
        <Icon className="text-muted-foreground size-5" strokeWidth={1.5} />
      )}
      <div className="space-y-1.5">
        <p className="text-foreground text-ui font-medium">{title}</p>
        {description && (
          <p className="text-muted-foreground mx-auto max-w-sm text-ui">
            {description}
          </p>
        )}
      </div>
      {action}
    </div>
  );
}

import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";

/**
 * The settings window frame (UX change U1): a large in-app window with a
 * left nav, a scrolling section body, and a sticky footer. Rendered twice —
 * App Settings and Project Settings — so both surfaces look and behave the
 * same. Decision D17: flat surfaces, hairline borders, accent only on the
 * active nav item.
 */
export interface ShellSection<K extends string> {
  key: K;
  label: string;
  icon: LucideIcon;
  /** Optional one-line hint under the label in the nav. */
  hint?: string;
  danger?: boolean;
}

interface SettingsShellProps<K extends string> {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  subtitle?: string;
  sections: ShellSection<K>[];
  active: K;
  onSelect: (key: K) => void;
  /** The active section's body. */
  children: ReactNode;
  /** Buttons for the active section; omitted for read-only sections. */
  footer?: ReactNode;
  /** A status or error line shown in the footer's left side. */
  footerNote?: ReactNode;
}

export function SettingsShell<K extends string>({
  open,
  onOpenChange,
  title,
  subtitle,
  sections,
  active,
  onSelect,
  children,
  footer,
  footerNote,
}: SettingsShellProps<K>) {
  const current = sections.find((s) => s.key === active) ?? sections[0];

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex h-[82vh] w-[92vw] max-w-5xl gap-0 overflow-hidden p-0 sm:max-w-5xl">
        <aside className="border-border bg-sidebar flex w-56 shrink-0 flex-col border-r">
          <div className="border-border border-b px-4 py-3">
            <DialogTitle className="text-foreground text-sm font-medium">{title}</DialogTitle>
            <DialogDescription className="text-muted-foreground truncate text-[11px]">
              {subtitle ?? ""}
            </DialogDescription>
          </div>
          <nav className="flex-1 space-y-0.5 p-2" aria-label={`${title} sections`}>
            {sections.map((section) => {
              const Icon = section.icon;
              const isActive = section.key === active;
              return (
                <button
                  key={section.key}
                  type="button"
                  onClick={() => onSelect(section.key)}
                  aria-current={isActive ? "page" : undefined}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-ui",
                    isActive
                      ? "bg-accent text-foreground"
                      : "text-muted-foreground hover:bg-hover-surface hover:text-foreground",
                    section.danger && !isActive && "text-destructive/80 hover:text-destructive",
                  )}
                >
                  <Icon className="size-4 shrink-0" strokeWidth={1.5} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">{section.label}</span>
                    {section.hint && (
                      <span className="text-muted-foreground block truncate text-[11px]">
                        {section.hint}
                      </span>
                    )}
                  </span>
                </button>
              );
            })}
          </nav>
        </aside>

        <div className="flex min-w-0 flex-1 flex-col">
          <header className="border-border flex h-11 shrink-0 items-center border-b px-6">
            <h2 className="text-foreground text-sm font-medium">{current?.label}</h2>
          </header>
          <ScrollArea className="min-h-0 flex-1">
            <div className="max-w-2xl space-y-6 px-6 py-5">{children}</div>
          </ScrollArea>
          {(footer || footerNote) && (
            <footer className="border-border bg-background flex shrink-0 items-center gap-3 border-t px-6 py-3">
              <div className="text-muted-foreground min-w-0 flex-1 text-ui">{footerNote}</div>
              <div className="flex shrink-0 items-center gap-2">{footer}</div>
            </footer>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** A labelled group inside a section body. */
export function SettingsGroup({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <section className="space-y-3">
      <div>
        <h3 className="text-foreground text-ui font-medium">{title}</h3>
        {description && <p className="text-muted-foreground text-xs">{description}</p>}
      </div>
      {children}
    </section>
  );
}

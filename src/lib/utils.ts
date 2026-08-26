import { clsx, type ClassValue } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

/**
 * `text-ui` (index.css) is a font-size/line-height token, not a color — but
 * `twMerge`'s default config only knows the built-in `text-{color}` group and
 * treats `text-ui` as a member of it. Left unconfigured, `cn("text-foreground",
 * "text-ui")` silently drops one of the two, in either order, because both
 * look like the same "text color" conflict to the merger. Registering it as
 * its own group keeps it independent of `text-{color}` utilities.
 */
const twMerge = extendTailwindMerge({
  extend: {
    classGroups: {
      "font-size": ["text-ui"],
    },
  },
});

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

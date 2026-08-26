import { useLayoutEffect, useRef, useState } from "react";

/**
 * Tracks whether an element's text is currently clipped by `truncate`, so a
 * tooltip can be shown only when there's actually more to read — not on
 * every hover regardless of whether the name fits. Re-checks on resize
 * since the rail's width (and therefore what fits) can change at any time.
 */
export function useIsTruncated<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [isTruncated, setIsTruncated] = useState(false);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;

    const check = () => setIsTruncated(el.scrollWidth > el.clientWidth);
    check();

    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  });

  return { ref, isTruncated };
}

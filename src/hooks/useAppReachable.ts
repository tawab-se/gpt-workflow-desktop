import { useEffect, useState } from "react";

import { PREVIEW_POLL_MS } from "@/lib/constants";
import * as ipc from "@/lib/ipc";

/**
 * Whether anything is currently answering an address.
 *
 * Every "open in browser" control needs this, and each one that guessed
 * instead got it wrong the same way: a succeeded run or a non-empty URL stays
 * true after the user stops the server, so the button stayed enabled and sent
 * the browser to a connection-refused page. That reads as the app being broken
 * rather than as the server being off.
 *
 * Polled rather than event-driven because a dev server can stop for reasons
 * this app never sees — a crash, or a terminal the user closed — and the only
 * honest answer comes from asking the address. The probe is a TCP connect, so
 * it costs the server nothing.
 */
export function useAppReachable(url: string | null | undefined): boolean {
  const [reachable, setReachable] = useState(false);
  const address = url?.trim() ?? "";

  useEffect(() => {
    if (!address) {
      setReachable(false);
      return;
    }
    let live = true;
    const probe = () => {
      void ipc
        .checkAppUrl(address)
        .then((ok) => live && setReachable(ok))
        // A refused connection is a normal state here, not a fault to report.
        .catch(() => live && setReachable(false));
    };
    probe();
    const timer = setInterval(probe, PREVIEW_POLL_MS);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [address]);

  return reachable;
}

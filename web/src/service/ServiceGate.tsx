import { useLayoutEffect, useRef, type ReactNode } from "react";
import type { SessionMeta } from "../protocol";
import { HeldControl } from "../ui/tooltip/heldControl";
import { heldReason, type ServiceFunction } from "./serviceFunctions";
export { useSessionMeta } from "./sessionOffers";

export const CONTROLS =
  "button, a[href], input, select, textarea, [role='button'], [role='menuitem'], [role='tab'], [role='switch'], [role='checkbox'], [role='combobox'], [contenteditable='true']";

/** A control inside a held region: reachable, announced, never natively
 * disabled, because a disabled button takes no focus and says no reason. */
function hold(region: HTMLElement, reason: string): void {
  for (const node of region.querySelectorAll<HTMLElement>(CONTROLS)) {
    if (node.getAttribute("aria-disabled") !== "true") node.setAttribute("aria-disabled", "true");
    if (node.getAttribute("aria-description") !== reason)
      node.setAttribute("aria-description", reason);
    if (node.hasAttribute("disabled")) node.removeAttribute("disabled");
    if (node.hasAttribute("title")) node.removeAttribute("title");
    if (node.matches("button[tabindex='-1'].Mui-disabled")) node.tabIndex = 0;
  }
}

export function Held({ reason, block, children }: { reason: string; block: boolean; children: ReactNode }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const region = ref.current;
    if (!region) return undefined;
    hold(region, reason);
    const observer = new MutationObserver(() => hold(region, reason));
    observer.observe(region, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["disabled", "aria-disabled", "title"],
    });
    return () => observer.disconnect();
  }, [reason]);
  return (
    <HeldControl.Provider value>
      <span ref={ref} data-service-region="" data-service-later={reason} style={{ ...(block ? { display: "grid", gridTemplateColumns: "minmax(0, 1fr)" } : { display: "contents" }) }}>
        {children}
      </span>
    </HeldControl.Provider>
  );
}

/** Keeps a function in its usual place and holds it while the decision list
 * says so. An available function renders exactly as without this wrapper. */
export function ServiceGate({
  fn,
  session,
  offers,
  block = false,
  children,
}: {
  /** Absent: a control every service has. */
  fn: ServiceFunction | undefined;
  session?: string | null | undefined;
  offers?: SessionMeta | undefined;
  /** One block of a stacked form, which spaces its direct children. */
  block?: boolean;
  children: ReactNode;
}): React.JSX.Element {
  const reason = fn && heldReason(fn, session, offers);
  return reason ? <Held reason={reason} block={block}>{children}</Held> : <>{children}</>;
}

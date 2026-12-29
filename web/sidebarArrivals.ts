// The session list holds back sessions that arrive while somebody reads it.
// One that comes back from Trash is what the person just asked for, so it is
// shown at once. The other arrivals keep the original rule.
import { useLayoutEffect, useRef, useState } from "react";
import { newServiceOnly } from "./src/auth/probeLater";
import { useDeferredSidebarOrder as original } from "./src/sessions/useDeferredSidebarOrder";
import { useStoreSelector } from "./src/store/state";

export type { SidebarReading } from "./src/sessions/useDeferredSidebarOrder";

/** Whether the shown order lacks a session that was in Trash before. */
export function lacksReturned(
  incoming: readonly string[],
  shown: readonly string[],
  returned: (key: string) => boolean,
): boolean {
  const there = new Set(shown);
  return incoming.some((key) => !there.has(key) && returned(key));
}

export const useDeferredSidebarOrder: typeof original = (incoming, rows, listRef, reading) => {
  const result = original(incoming, rows, listRef, reading);
  const [, again] = useState(0);
  const trashed = useStoreSelector((state) => state.trashedSessions);
  const inTrash = useRef(new Set<string>());

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !newServiceOnly()) return;
    // WebKit says nothing when the row with the focus is removed. The list
    // would count as read, and hold arrivals back, until the next focus change.
    if (!list.contains(document.activeElement)) list.dispatchEvent(new FocusEvent("focusout"));
  }, [incoming, listRef, reading.held]);

  useLayoutEffect(() => {
    if (!newServiceOnly()) return;
    for (const session of trashed) inTrash.current.add(session.id);
    const returned = (key: string) => {
      const row = rows.get(key);
      return row?.kind === "session" && inTrash.current.has(row.session.id);
    };
    if (lacksReturned(incoming, result.order, returned)) {
      // The original takes an order that a person asked for as it is.
      result.allowExplicitOrder(incoming);
      again((n) => n + 1);
      return;
    }
    for (const key of result.order) {
      const row = rows.get(key);
      if (row?.kind === "session") inTrash.current.delete(row.session.id);
    }
  });
  return result;
};

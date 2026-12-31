// The session list holds back sessions that arrive while somebody reads it.
// One that this person takes back from Trash is what they just asked for, so
// that single row is shown at once. Every other arrival and every new order
// keeps the original rule, also a return which another device asked for.
import { useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { newServiceOnly } from "./src/auth/probeLater";
import { useDeferredSidebarOrder as original } from "./src/sessions/useDeferredSidebarOrder";

export type { SidebarReading } from "./src/sessions/useDeferredSidebarOrder";

/** The sessions this page asked back. The adapter tells before it asks. */
const asked = new Map<string, number>();
const changed = new Set<() => void>();
let version = 0;
function renew(): void {
  version++;
  for (const each of changed) each();
}
if (typeof window !== "undefined")
  window.addEventListener("matrix-session-return", (event) => {
    const { id, wanted } = (event as CustomEvent<{ id: string; wanted: boolean }>).detail;
    if (wanted) asked.set(id, Date.now());
    else asked.delete(id);
    renew();
  });

/** The shown order with the rows asked for, each behind the row it follows. */
export function withReturned(
  shown: readonly string[],
  incoming: readonly string[],
  depth: (key: string) => number,
  wanted: (key: string) => boolean,
): string[] {
  const order = [...shown];
  const there = new Set(shown);
  incoming.forEach((key, index) => {
    if (there.has(key) || !wanted(key)) return;
    let before = index - 1;
    while (before >= 0 && !there.has(incoming[before]!)) before--;
    let at = before < 0 ? 0 : order.indexOf(incoming[before]!) + 1;
    // Never between a row and what belongs to it.
    while (at < order.length && depth(order[at]!) > depth(key)) at++;
    order.splice(at, 0, key);
    there.add(key);
  });
  return order;
}

const item = "[data-desktop-item]";
const same = (a: readonly string[], b: readonly string[]) =>
  a.length === b.length && a.every((key, index) => b[index] === key);

export const useDeferredSidebarOrder: typeof original = (incoming, rows, listRef, reading) => {
  const result = original(incoming, rows, listRef, reading);
  useSyncExternalStore(
    (each) => {
      changed.add(each);
      return () => changed.delete(each);
    },
    () => version,
  );
  const last = useRef(result.order);
  /** Where the pointer rests, or the finger while it is down. */
  const pointer = useRef<{ x: number; y: number; finger: Element | null } | null>(null);
  /** These rows would move it, and no scroll can make up for that. */
  const waiting = useRef(new Set<string>());
  const resizing = useRef<ResizeObserver | null>(null);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !newServiceOnly()) return;
    // WebKit says nothing when the row with the focus is removed. The list
    // would count as read, and hold arrivals back, until the next focus change.
    if (!list.contains(document.activeElement)) list.dispatchEvent(new FocusEvent("focusout"));
  }, [incoming, listRef, reading.held]);

  useEffect(() => {
    let lifted: ReturnType<typeof setTimeout> | undefined;
    const release = () => {
      resizing.current?.disconnect();
      resizing.current = null;
    };
    const free = () => {
      if (waiting.current.size === 0) return;
      waiting.current.clear();
      renew();
    };
    // Only keep where it is. WebKit tells no row of a pointer that rests
    // while a dialog above the list closes, so the row is looked up later.
    const move = (event: PointerEvent) => {
      release();
      clearTimeout(lifted);
      const finger = event.pointerType !== "mouse" && event.target instanceof Element ? event.target : null;
      pointer.current = { x: event.clientX, y: event.clientY, finger };
      if (waiting.current.size > 0 && !listRef.current?.contains(event.target as Node)) free();
    };
    // The click of a tap comes after the finger has left.
    const up = (event: PointerEvent) => {
      if (event.pointerType === "mouse") return;
      clearTimeout(lifted);
      lifted = setTimeout(() => {
        pointer.current = null;
        free();
      }, 400);
    };
    const out = () => {
      release();
      pointer.current = null;
      free();
    };
    window.addEventListener("pointermove", move, { passive: true });
    window.addEventListener("pointerdown", move, true);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    document.documentElement.addEventListener("mouseleave", out);
    return () => {
      release();
      clearTimeout(lifted);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerdown", move, true);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      document.documentElement.removeEventListener("mouseleave", out);
    };
  }, [listRef]);

  const wanted = (key: string) => {
    const row = rows.get(key);
    return row?.kind === "session" && asked.has(row.session.id) && !waiting.current.has(key);
  };
  let order = asked.size === 0 ? result.order
    : withReturned(result.order, incoming, (key) => rows.get(key)?.depth ?? 0, wanted);
  // The same rows stay the same array for everything that depends on it.
  if (same(order, result.order)) order = result.order;
  else if (same(order, last.current)) order = last.current;

  const there = order === result.order ? undefined : new Set([...result.order, ...last.current]);
  const added = there ? order.filter((key) => !there.has(key)) : [];
  // The page still shows the previous order here.
  const at = added.length > 0 ? pointer.current : null;
  const row = at && (at.finger ?? document.elementFromPoint(at.x, at.y))?.closest<HTMLElement>(item);
  const under = row && listRef.current?.contains(row) ? row.dataset["desktopItem"] : undefined;
  const place = () => listRef.current?.querySelector(`[data-desktop-item="${CSS.escape(under ?? "")}"]`)
    ?.getBoundingClientRect().top;
  const before = under === undefined ? undefined : place();
  useLayoutEffect(() => {
    const list = listRef.current;
    last.current = order;
    for (const key of result.order) {
      const row = rows.get(key);
      // It can still stand here from before it went to Trash.
      if (row?.kind === "session" && Date.now() - (asked.get(row.session.id) ?? 0) > 30_000)
        asked.delete(row.session.id);
    }
    if (!list || before === undefined) return;
    const moved = () => (place() ?? before) - before;
    const { scrollTop } = list;
    if (Math.abs(moved()) >= 1) list.scrollTop += moved();
    if (Math.abs(moved()) < 1) {
      // A restored desktop row can grow after its first layout. Keep the
      // same row under a resting mouse, without fighting a user scroll.
      if (!at || at.finger) return;
      resizing.current?.disconnect();
      let adjusted = list.scrollTop;
      const observer = new ResizeObserver(() => {
        if (at !== pointer.current || list.scrollTop !== adjusted) return observer.disconnect();
        const drift = moved();
        if (Math.abs(drift) >= 1) list.scrollTop += drift;
        adjusted = list.scrollTop;
      });
      resizing.current = observer;
      for (const key of added) {
        const addedRow = rows.get(key);
        if (addedRow?.kind !== "session") continue;
        const element = list.querySelector(`[data-desktop-item="${CSS.escape(addedRow.session.id)}"]`);
        if (element) observer.observe(element, { box: "border-box" });
      }
      return;
    }
    list.scrollTop = scrollTop;
    for (const key of added) waiting.current.add(key);
    renew();
  });
  return { ...result, order };
};

import { useLayoutEffect, useRef, useState } from "react";
import type { SessionTreeRow } from "../sessionTree";

/** Only defer a permutation of the same tree, or sessions that just arrived in
 * it. Other structural changes (fold, delete, reparent) must remain canonical
 * and cannot be painted as an invalid flat tree. Row facts always come from
 * the newest snapshot. */
export function deferSidebarOrder(
  previous: string[],
  incoming: string[],
  interacting: boolean,
  arrived: (key: string) => boolean = () => false,
): string[] {
  if (!interacting) return incoming;
  const shown = new Set(previous);
  const kept = incoming.filter((key) => shown.has(key) || !arrived(key));
  if (previous.length !== kept.length) return incoming;
  const keys = new Set(kept);
  return previous.every((key) => keys.has(key)) ? previous : incoming;
}

function parent(row: SessionTreeRow): string | null {
  if (row.kind === "folder") return row.folder.parent;
  if (row.kind === "session-child" || row.kind === "session-child-overflow") return row.parentId;
  return row.folder;
}

function sameTopology(a: SessionTreeRow | undefined, b: SessionTreeRow | undefined): boolean {
  return !!a && !!b && a.kind === b.kind && a.depth === b.depth && parent(a) === parent(b);
}

export interface SidebarReading {
  sessions: ReadonlyMap<string, unknown>;
  activeId: string | null;
  /** Someone reads the list for as long as it is open (a drawer). */
  held: boolean;
}

/** No row state, geometry reads or work on pointermove. Only release a
 * pending permutation when all interaction owners have left the list. */
export function useDeferredSidebarOrder(
  incoming: string[],
  rows: ReadonlyMap<string, SessionTreeRow>,
  listRef: React.RefObject<HTMLUListElement | null>,
  { sessions, activeId, held }: SidebarReading,
) {
  const committed = useRef({ order: incoming, rows });
  const deferred = useRef(false);
  const explicit = useRef<string[] | null>(null);
  const interaction = useRef({ hovered: false, pressed: false, scrolling: false, focused: false });
  const [, retry] = useState(0);
  const heldRef = useRef(held);
  heldRef.current = held;
  // Back from the background the list is hours old, and nobody has read it yet:
  // it may change under an open drawer until it is touched.
  const unread = useRef(false);
  const engaged = () => {
    const { pressed, scrolling, hovered, focused } = interaction.current;
    return pressed || scrolling || (!unread.current && (heldRef.current || hovered || focused));
  };
  // Every session listed when the order was last canonical. One that is not in
  // here was created elsewhere; unfolding or filing a known one is this user's.
  const known = useRef(sessions);
  const arrived = (key: string) => {
    const row = rows.get(key);
    return (
      row?.kind === "session" &&
      known.current.size > 0 &&
      !known.current.has(row.session.id) &&
      row.session.id !== activeId
    );
  };
  const previous = committed.current;
  const changed =
    incoming.length !== previous.order.length ||
    incoming.some((key, index) => key !== previous.order[index]);
  const interacting = changed && engaged();
  const sameTree =
    interacting &&
    incoming.every(
      (key) => arrived(key) || sameTopology(rows.get(key), previous.rows.get(key)),
    );
  const requested = explicit.current;
  const explicitMatch =
    requested?.length === incoming.length &&
    requested.every((key, index) => incoming[index] === key);
  const order = !changed
    ? previous.order
    : deferSidebarOrder(previous.order, incoming, sameTree && !explicitMatch, arrived);

  useLayoutEffect(() => {
    committed.current = { order, rows };
    deferred.current = changed && order === previous.order;
    if (changed) explicit.current = null;
    if (!deferred.current) known.current = sessions;
  });

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let frame = 0;
    const release = () => {
      if (deferred.current && !engaged()) retry((n) => n + 1);
    };
    const enter = () => {
      interaction.current.hovered = true;
    };
    const leave = () => {
      interaction.current.hovered = false;
      release();
    };
    const back = () => {
      if (document.visibilityState !== "visible") return;
      unread.current = true;
      release();
    };
    const down = () => {
      unread.current = false;
      interaction.current.pressed = true;
    };
    const up = () => {
      interaction.current.pressed = false;
      // The sortable's pointerup handler commits the explicit drop first.
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(release);
    };
    const scroll = () => {
      unread.current = false;
      interaction.current.scrolling = true;
      clearTimeout(timer);
      timer = setTimeout(() => {
        interaction.current.scrolling = false;
        release();
      }, 120);
    };
    const focus = () => {
      interaction.current.focused = true;
    };
    const blur = (event: FocusEvent) => {
      if (event.relatedTarget instanceof Node && list.contains(event.relatedTarget)) return;
      interaction.current.focused = false;
      release();
    };
    interaction.current.focused = list.contains(document.activeElement);
    list.addEventListener("pointerenter", enter);
    list.addEventListener("pointerleave", leave);
    list.addEventListener("pointerdown", down, true);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    list.addEventListener("wheel", scroll, { passive: true });
    list.addEventListener("scroll", scroll, { passive: true });
    list.addEventListener("focusin", focus);
    list.addEventListener("focusout", blur);
    document.addEventListener("visibilitychange", back);
    return () => {
      clearTimeout(timer);
      cancelAnimationFrame(frame);
      list.removeEventListener("pointerenter", enter);
      list.removeEventListener("pointerleave", leave);
      list.removeEventListener("pointerdown", down, true);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      list.removeEventListener("wheel", scroll);
      list.removeEventListener("scroll", scroll);
      list.removeEventListener("focusin", focus);
      list.removeEventListener("focusout", blur);
      document.removeEventListener("visibilitychange", back);
    };
  }, [listRef]);
  return {
    order,
    allowExplicitOrder: (requested: string[]) => {
      explicit.current = requested.some((key, index) => order[index] !== key) ? requested : null;
    },
  };
}

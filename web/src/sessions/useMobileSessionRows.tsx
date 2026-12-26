import type React from "react";
import { useLayoutEffect, useRef, useState } from "react";
import type { SessionTreeRow } from "../sessionTree";

/** A list this short is mounted whole. */
const SHORT_LIST = 40;
const FALLBACK_HEIGHT = 60;

export interface RowPlace {
  readonly top: number;
  readonly height: number;
}

export type RowPlaces = ReadonlyMap<string, RowPlace>;

export const NO_PLACES = (): RowPlaces => new Map();

/** Rows and the gaps that stand in for the sessions left out, in list order. */
export type SessionListPart = string | { readonly gap: readonly string[]; readonly height: number };

export function SessionRowsGap({
  gap,
  height,
}: Exclude<SessionListPart, string>): React.JSX.Element {
  return <li aria-hidden data-rows-gap={gap[0]} style={{ height, listStyle: "none" }} />;
}

export function sessionListParts(
  order: readonly string[],
  leftOut: (key: string) => boolean,
  heightOf: (key: string) => number,
): SessionListPart[] {
  const parts: SessionListPart[] = [];
  let gap: { gap: string[]; height: number } | null = null;
  for (const key of order) {
    if (!leftOut(key)) {
      gap = null;
      parts.push(key);
      continue;
    }
    if (!gap) parts.push((gap = { gap: [], height: 0 }));
    gap.gap.push(key);
    gap.height += heightOf(key);
  }
  return parts;
}

/** The rows within any of the bands (content pixels). */
export function rowsWithin(
  places: ReadonlyMap<string, RowPlace>,
  bands: readonly (readonly [number, number])[],
): Set<string> {
  const keys = new Set<string>();
  for (const [key, { top, height }] of places) {
    if (bands.some(([start, end]) => top + height > start && top < end)) keys.add(key);
  }
  return keys;
}

/**
 * Which rows of the Mobile Sessions list are mounted. The closed list stays in
 * the document behind the page, and the browser pays for each of its rows
 * whenever the keyboard changes the size of the page. So it holds only the rows
 * that opening it shows: those at its scroll position and those around the
 * current session, where it scrolls to. The open list mounts rows ahead of the
 * reader and lets none go until it closes.
 *
 * Only session rows are ever left out; a gap keeps their exact height.
 */
export function useMobileSessionRows(
  listRef: React.RefObject<HTMLUListElement | null>,
  /** Set to where all rows are in the viewport, for a drag that starts. */
  placesRef: React.RefObject<() => RowPlaces>,
  {
    open,
    order,
    rowByKey,
    targets,
  }: {
    /** Null outside the drawer, where every row is mounted. */
    open: boolean | null;
    order: readonly string[];
    rowByKey: ReadonlyMap<string, SessionTreeRow>;
    /** Rows the list may scroll to: the current session, a row just moved. */
    targets: readonly (string | null)[];
  },
): readonly SessionListPart[] {
  const [mounted, setMounted] = useState<ReadonlySet<string>>(new Set());
  const heights = useRef(new Map<string, number>());
  const typical = useRef(FALLBACK_HEIGHT);
  const anchor = useRef<{ key: string; top: number } | null>(null);
  const windowed = open !== null && order.length > SHORT_LIST;
  const heightOf = (key: string): number => heights.current.get(key) ?? typical.current;
  const parts = sessionListParts(
    order,
    (key) =>
      windowed &&
      rowByKey.get(key)?.kind === "session" &&
      !mounted.has(key) &&
      !targets.includes(key),
    heightOf,
  );

  /** Where every row is in the content of the list, mounted or not. */
  const places = (list: HTMLElement): Map<string, RowPlace> => {
    const found = new Map<string, RowPlace>();
    const elements = new Map<string, HTMLElement>();
    for (const child of list.children) {
      if (!(child instanceof HTMLElement)) continue;
      const key = child.dataset.desktopItem ?? child.dataset.rowsGap;
      if (key) elements.set(key, child);
    }
    for (const part of parts) {
      const element = elements.get(typeof part === "string" ? part : (part.gap[0] ?? ""));
      if (!element) continue;
      let top = element.offsetTop;
      if (typeof part === "string") {
        found.set(part, { top, height: element.offsetHeight });
        continue;
      }
      for (const key of part.gap) {
        found.set(key, { top, height: heightOf(key) });
        top += heightOf(key);
      }
    }
    return found;
  };

  const settle = (): void => {
    const list = listRef.current;
    if (!windowed || !list || list.clientHeight === 0) return;
    const rows = places(list);
    const { clientHeight: view, scrollTop } = list;
    const pad = view * (open ? 1.5 : 0.25);
    const bands: [number, number][] = [[scrollTop - pad, scrollTop + view + pad]];
    for (const target of targets) {
      const place = target ? rows.get(target) : undefined;
      if (place) bands.push([place.top - view * 0.5, place.top + view * 0.75]);
    }
    const wanted = rowsWithin(rows, bands);
    if (open) for (const key of mounted) if (rows.has(key)) wanted.add(key);
    if (wanted.size === mounted.size && [...wanted].every((key) => mounted.has(key))) return;
    const gaps = new Set(parts.flatMap((part) => (typeof part === "string" ? [] : part.gap)));
    for (const [key, { top, height }] of rows) {
      if (gaps.has(key)) continue;
      if (rowByKey.get(key)?.kind === "session") {
        heights.current.set(key, height);
        typical.current = height;
      }
      if (top >= scrollTop && !anchor.current && wanted.has(key))
        anchor.current = { key, top: top - scrollTop };
    }
    setMounted(wanted);
  };
  const settleRef = useRef(settle);
  settleRef.current = settle;

  // Rows that were taller or shorter than expected must not move the reader.
  useLayoutEffect(() => {
    const list = listRef.current;
    const kept = anchor.current;
    anchor.current = null;
    const place = list && kept ? places(list).get(kept.key) : undefined;
    if (!list || !kept || !place) return;
    const drift = place.top - list.scrollTop - kept.top;
    if (Math.abs(drift) >= 1) list.scrollTop += drift;
  }, [mounted]);

  // Before paint, so that a fold or a move never shows a gap.
  const target = targets.join(" ");
  useLayoutEffect(() => settleRef.current(), [windowed, open, order, target]);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !windowed) return undefined;
    const update = (): void => settleRef.current();
    list.addEventListener("scroll", update, { passive: true });
    // The keyboard makes the closed list shorter, which needs no other rows.
    let tallest = list.clientHeight;
    const observer = new ResizeObserver(() => {
      if (list.clientHeight <= tallest) return;
      tallest = list.clientHeight;
      update();
    });
    observer.observe(list);
    return () => {
      list.removeEventListener("scroll", update);
      observer.disconnect();
    };
  }, [listRef, windowed]);

  placesRef.current = () => {
    const list = listRef.current;
    if (!list || !windowed) return NO_PLACES();
    const shift = list.getBoundingClientRect().top + list.clientTop - list.scrollTop;
    return new Map(
      [...places(list)].map(([key, { top, height }]) => [key, { top: top + shift, height }]),
    );
  };
  return parts;
}

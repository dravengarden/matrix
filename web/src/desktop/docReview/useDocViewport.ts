import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { DocumentBlock } from "./blockSegmenter";
import { tableRowKey } from "./translationModel";

interface ScrollAnchor {
  index: number;
  tableRow?: string;
  top: number;
  scrollTop: number;
}

function firstIntersecting(rows: readonly (HTMLElement | null)[], length: number, top: number) {
  // Sorted, mounted block rows. A long document must not read every preceding
  // row's layout on each scroll event.
  let lo = 0,
    hi = length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const row = rows[mid];
    if (row && row.getBoundingClientRect().bottom > top) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function sameIndices(a: readonly number[], b: readonly number[]) {
  return a.length === b.length && a.every((n, i) => n === b[i]);
}
function sameSet(a: ReadonlySet<string>, b: ReadonlySet<string>) {
  return a.size === b.size && [...a].every((key) => b.has(key));
}

function firstVisibleTableRow(row: HTMLElement, top: number) {
  return [...row.querySelectorAll<HTMLElement>("[data-doc-table-row]")].find(
    (tr) => tr.getBoundingClientRect().bottom > top,
  );
}

/** Scroll events of one gesture, momentum included, come closer than this. */
const SETTLED_MS = 140;
/** Screens translated ahead of the reader, in the direction of travel. */
const READ_AHEAD_SCREENS = 2;

/** The scrollport (not the window) determines comparison layout and priority. */
export function useDocViewport(blocks: readonly DocumentBlock[]) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const rowRefs = useRef<(HTMLElement | null)[]>([]);
  const anchor = useRef<ScrollAnchor | null>(null);
  const lastScroll = useRef(Number.NEGATIVE_INFINITY);
  const [visible, setVisible] = useState<number[]>([]);
  const [onScreen, setOnScreen] = useState(0);
  const [tableRows, setTableRows] = useState<ReadonlySet<string>>(new Set());
  const [wide, setWide] = useState(false);
  const capture = useCallback(() => {
    const scroller = scrollRef.current;
    if (!scroller || anchor.current) return;
    const bounds = scroller.getBoundingClientRect();
    const index = firstIntersecting(rowRefs.current, blocks.length, bounds.top);
    const row = rowRefs.current[index];
    if (!row || row.getBoundingClientRect().top >= bounds.bottom) return;
    const tr = firstVisibleTableRow(row, bounds.top);
    // In a large table one block can span several screens. Anchor the actual
    // EN/ZH logical row rather than the table's offscreen top.
    const actual = tr && tr.getBoundingClientRect().top < bounds.bottom ? tr : row;
    anchor.current = {
      index,
      top: actual.getBoundingClientRect().top,
      scrollTop: scroller.scrollTop,
      ...(actual !== row && tr?.dataset.docTableRow !== undefined
        ? {
            tableRow: `${tr.dataset.docTableRow}:${tr.hasAttribute("data-translation-row") ? "zh" : "en"}`,
          }
        : {}),
    };
  }, [blocks.length]);
  const restore = useCallback(() => {
    const captured = anchor.current;
    anchor.current = null;
    const scroller = scrollRef.current;
    if (!captured || !scroller) return;
    // A manual scroll between scheduling and commit must win.
    if (Math.abs(scroller.scrollTop - captured.scrollTop) > 1) return;
    const row = rowRefs.current[captured.index];
    if (!row) return;
    const [tableRow, lang] = captured.tableRow?.split(":") ?? [];
    const target =
      tableRow === undefined
        ? row
        : ([...row.querySelectorAll<HTMLElement>("[data-doc-table-row]")].find(
            (tr) =>
              tr.dataset.docTableRow === tableRow &&
              tr.hasAttribute("data-translation-row") === (lang === "zh"),
          ) ?? row);
    scroller.scrollTop += target.getBoundingClientRect().top - captured.top;
  }, []);
  /** Whether a row may change its text now. Setting `scrollTop` during a
   * gesture stops iOS momentum, so while the reader scrolls only rows below the
   * screen change. A row holding the selection waits until it is released. */
  const mayChange = useCallback((index: number) => {
    const scroller = scrollRef.current;
    const row = rowRefs.current[index];
    if (!scroller || !row) return true;
    const selection = document.getSelection();
    if (selection && !selection.isCollapsed && selection.containsNode(row, true)) return false;
    if (performance.now() - lastScroll.current > SETTLED_MS) return true;
    return row.getBoundingClientRect().top >= scroller.getBoundingClientRect().bottom;
  }, []);
  /** Call back after a pause, by when the reader may have settled. */
  const whenSettled = useCallback((callback: () => void) => {
    const timer = setTimeout(callback, SETTLED_MS);
    return () => clearTimeout(timer);
  }, []);

  useLayoutEffect(() => {
    const scroll = scrollRef.current;
    if (!scroll) return;
    let frame = 0;
    let lastTop = scroll.scrollTop;
    let upward = false;
    function measure() {
      frame = 0;
      if (!scroll) return;
      const bounds = scroll.getBoundingClientRect();
      if (scroll.scrollTop !== lastTop) upward = scroll.scrollTop < lastTop;
      lastTop = scroll.scrollTop;
      const shown: number[] = [];
      const above: number[] = [];
      const ahead: number[] = [];
      const table = new Set<string>();
      if (bounds.height > 0 && bounds.width > 0) {
        const reach = bounds.height * READ_AHEAD_SCREENS;
        const top = upward ? bounds.top - reach : bounds.top;
        const below = upward ? bounds.bottom : bounds.bottom + reach;
        const start = firstIntersecting(rowRefs.current, blocks.length, top);
        for (let i = start; i < blocks.length; i++) {
          const row = rowRefs.current[i];
          if (!row) continue;
          const rect = row.getBoundingClientRect();
          if (rect.top >= below) break;
          if (rect.bottom <= top) continue;
          if (rect.bottom <= bounds.top) above.push(i);
          else (rect.top < bounds.bottom ? shown : ahead).push(i);
          if (blocks[i]?.table) {
            for (const tr of row.querySelectorAll<HTMLElement>("[data-doc-table-row]")) {
              const rect = tr.getBoundingClientRect();
              if (rect.top >= below) break;
              if (rect.bottom > top) table.add(tableRowKey(i, Number(tr.dataset.docTableRow)));
            }
          }
        }
      }
      // By priority: what is read now, then the nearest rows ahead.
      const next = [...shown, ...above.reverse(), ...ahead];
      setVisible((previous) => (sameIndices(previous, next) ? previous : next));
      setOnScreen(shown.length);
      setTableRows((previous) => (sameSet(previous, table) ? previous : table));
      setWide(scroll.clientWidth >= 960);
    }
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    const scrolled = () => {
      lastScroll.current = performance.now();
      schedule();
    };
    scroll.addEventListener("scroll", scrolled, { passive: true });
    const resize = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(schedule);
    resize?.observe(scroll);
    if (contentRef.current) resize?.observe(contentRef.current);
    measure();
    return () => {
      scroll.removeEventListener("scroll", scrolled);
      resize?.disconnect();
      cancelAnimationFrame(frame);
      anchor.current = null;
    };
  }, [blocks]);
  return {
    scrollRef,
    contentRef,
    rowRefs,
    visible,
    /** How many of `visible`, from its start, are on the screen. */
    onScreen,
    tableRows,
    wide,
    capture,
    restore,
    mayChange,
    whenSettled,
  };
}

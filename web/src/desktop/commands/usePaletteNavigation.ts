import { useEffect, useMemo, useRef, useState, type MutableRefObject, type RefObject } from "react";
import type { CompactPickerMode } from "../../ui/workbench/FuzzyPickerCompact";
import { createPickerSearch, loadFrecency } from "../../ui/workbench/fuzzyPickerSearch";
import { firstSelectablePaletteIndex, stepPaletteSelection } from "./commandPaletteModel";
import type { DesktopPaletteItem } from "./desktopPaletteItems";
import { isHintActionable } from "./hintTargets";
import { PALETTE_SCOPES, paletteEntries, paletteScopeAfter } from "./paletteResults";
import { desktopPickLabels } from "./sessionJump";

export interface PaletteControls {
  mode: CompactPickerMode;
  query: string;
  move: (delta: number) => void;
  halfPage: () => number;
  activate: () => void;
  clearQuery: () => void;
  normal: () => void;
  insert: () => void;
  cycle: (direction: 1 | -1) => void;
  scope: (index: number) => void;
  end: (last: boolean) => void;
  label: (key: string) => void;
  armLabels: () => void;
  cancelLabels: () => void;
  onClose: () => void;
  pendingG: MutableRefObject<number>;
}

function usePaletteSearch(items: readonly DesktopPaletteItem[], initialScope: string) {
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState(initialScope);
  const [openedAt] = useState(Date.now);
  const [frecency] = useState(loadFrecency);
  useEffect(() => setScope(initialScope), [initialScope]);
  const search = useMemo(
    () => createPickerSearch(items, { now: openedAt, frecency }),
    [items, openedAt, frecency],
  );
  const found = useMemo(() => search(query, scope), [search, query, scope]);
  const activeScope = found.prefixTab ?? scope;
  const entries = useMemo(
    () =>
      paletteEntries(
        found.results,
        activeScope === "all",
        found.query.groups.length === 0,
        frecency,
      ),
    [found, activeScope, frecency],
  );
  const payloads = useMemo(() => entries.map((entry) => entry.result.item.payload), [entries]);
  const resetKey = JSON.stringify([query, scope]);
  const changeScope = (next: string) => {
    setScope(next);
    if (found.prefixTab) setQuery(query.slice(1).trimStart());
  };
  return {
    query,
    scope,
    activeScope,
    found,
    entries,
    payloads,
    resetKey,
    openedAt,
    setQuery,
    changeScope,
  };
}

interface PaletteCursor {
  readonly key: string;
  readonly id: string | undefined;
}
function cursorIndex(
  cursor: PaletteCursor,
  key: string,
  items: readonly DesktopPaletteItem[],
): number {
  const index = cursor.key === key ? items.findIndex((item) => item.id === cursor.id) : -1;
  return index >= 0 && (items[index]!.available || !items.some((item) => item.available))
    ? index
    : firstSelectablePaletteIndex(items);
}

/** Re-anchor for a new query/scope; otherwise keep the same item identity
 * while live sessions/registers update and reorder. Derive without calling
 * setState during render so typing never double-renders the palette. */
function usePaletteCursor(items: readonly DesktopPaletteItem[], key: string) {
  const [cursor, setCursor] = useState<PaletteCursor>(() => ({
    key,
    id: items[firstSelectablePaletteIndex(items)]?.id,
  }));
  const selected = cursorIndex(cursor, key, items);
  const current = items[selected];
  const latest = useRef({ items, key });
  latest.current = { items, key };
  const choose = useMemo(
    () => (next: number) => {
      const { items: curItems, key: curKey } = latest.current;
      const nextId = curItems[next]?.id;
      setCursor((prior) =>
        prior.key === curKey && prior.id === nextId ? prior : { key: curKey, id: nextId },
      );
    },
    [],
  );
  const move = useMemo(
    () => (delta: number) => {
      const { items: curItems, key: curKey } = latest.current;
      setCursor((prior) => {
        let next = cursorIndex(prior, curKey, curItems);
        for (let step = 0; step < Math.abs(delta); step++)
          next = stepPaletteSelection(curItems, next, delta > 0 ? 1 : -1);
        const nextId = curItems[next]?.id;
        return prior.key === curKey && prior.id === nextId ? prior : { key: curKey, id: nextId };
      });
    },
    [],
  );
  const end = useMemo(
    () => (last: boolean) => {
      const { items: curItems } = latest.current;
      const tail = curItems.findLastIndex((item) => item.available);
      choose(
        last
          ? tail >= 0
            ? tail
            : Math.max(0, curItems.length - 1)
          : firstSelectablePaletteIndex(curItems),
      );
    },
    [choose],
  );
  return { selected, current, choose, move, end };
}

interface PaletteLabels {
  readonly assigned: ReadonlyMap<string, string>;
  readonly prefix: string;
}
const NO_LABELS: ReadonlyMap<string, string> = new Map();

function visiblePaletteLabels(list: HTMLElement | null): PaletteLabels | null {
  const rows = [...(list?.querySelectorAll<HTMLElement>("[data-ui-fuzzy-row]") ?? [])].filter(
    (row) => row.dataset.uiFuzzyRow && isHintActionable(row),
  );
  const labels = desktopPickLabels(rows.length);
  return rows.length
    ? {
        assigned: new Map(rows.map((row, index) => [row.dataset.uiFuzzyRow!, labels[index]!])),
        prefix: "",
      }
    : null;
}

/** Bind labels to visible identities, not mutable result indices. A label
 * moves the cursor; only the ordinary run verb can execute a command. */
function usePaletteLabels(
  listRef: RefObject<HTMLDivElement | null>,
  items: readonly DesktopPaletteItem[],
  choose: (index: number) => void,
  resetKey: string,
) {
  const [labels, setLabels] = useState<PaletteLabels | null>(null);
  useEffect(() => setLabels(null), [resetKey]);
  const cancel = () => setLabels(null);
  const handle = (key: string) => {
    if (!labels) return;
    const prefix = labels.prefix + key.toLowerCase();
    const match = [...labels.assigned].find(([, label]) => label === prefix);
    if (match) {
      const idx = items.findIndex((item) => item.id === match[0] && item.available);
      const row = listRef.current?.querySelector<HTMLElement>(`[data-palette-index="${idx}"]`);
      if (idx >= 0 && row && row.dataset.uiFuzzyRow === match[0] && isHintActionable(row))
        choose(idx);
      cancel();
    } else if ([...labels.assigned.values()].some((label) => label.startsWith(prefix))) {
      setLabels({ ...labels, prefix });
    } else cancel();
  };
  return {
    armed: labels !== null,
    display: labels
      ? new Map([...labels.assigned].filter(([, label]) => label.startsWith(labels.prefix)))
      : NO_LABELS,
    cancel,
    handle,
    arm: () => setLabels(visiblePaletteLabels(listRef.current)),
  };
}

export function usePaletteNavigation(
  items: readonly DesktopPaletteItem[],
  initialScope: string,
  run: (item: DesktopPaletteItem) => void,
  onClose: () => void,
) {
  const search = usePaletteSearch(items, initialScope);
  const cursor = usePaletteCursor(search.payloads, search.resetKey);
  const [vimMode, setVimMode] = useState<"insert" | "normal">("insert");
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const pendingG = useRef(0);
  const labels = usePaletteLabels(listRef, search.payloads, cursor.choose, search.resetKey);
  const mode: CompactPickerMode = labels.armed ? "labels" : vimMode;
  const changeScope = (next: string) => {
    pendingG.current = 0;
    labels.cancel();
    search.changeScope(next);
  };
  const changeQuery = (value: string) => {
    pendingG.current = 0;
    labels.cancel();
    search.setQuery(value);
  };
  const focusResults = () => (listRef.current ?? rootRef.current)?.focus({ preventScroll: true });
  const normal = () => {
    setVimMode("normal");
    labels.cancel();
    focusResults();
  };
  const inputFocus = () => {
    pendingG.current = 0;
    labels.cancel();
    setVimMode("insert");
  };
  const inputBlur = (next: Element | null) => {
    setVimMode("normal");
    if (next) return;
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) focusResults();
    });
  };
  const controls: PaletteControls = {
    mode,
    query: search.query,
    pendingG,
    onClose,
    activate: () => {
      if (cursor.current?.available) run(cursor.current);
    },
    move: cursor.move,
    halfPage: () => {
      const row = listRef.current?.querySelector<HTMLElement>("[data-palette-index]");
      return row && listRef.current
        ? Math.max(1, Math.floor(listRef.current.clientHeight / Math.max(1, row.offsetHeight) / 2))
        : 8;
    },
    end: cursor.end,
    clearQuery: () => changeQuery(""),
    normal,
    insert: () => {
      inputFocus();
      inputRef.current?.focus({ preventScroll: true });
    },
    cycle: (direction) => changeScope(paletteScopeAfter(search.activeScope, direction)),
    scope: (idx) => {
      const next = PALETTE_SCOPES[idx];
      if (next) changeScope(next.id);
    },
    label: labels.handle,
    armLabels: labels.arm,
    cancelLabels: labels.cancel,
  };
  return {
    ...search,
    ...cursor,
    mode,
    rootRef,
    inputRef,
    listRef,
    controls,
    labels: labels.display,
    inputFocus,
    inputBlur,
    changeQuery,
    changeScope,
    cancelLabelsOnScroll: () => {
      if (labels.armed) labels.cancel();
    },
  };
}

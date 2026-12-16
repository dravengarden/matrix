// Desktop's tab strip (FOCUS.md "Tabs"): the Sessions and Drafts kept open
// on this device, in strip order. Keys are workspace item keys: a session id
// or `draft:<id>`. Per device and never synced; Mobile has no tabs.
//
// Like VS Code and Zed, an item opened by browsing takes the single preview
// tab and the next one opened replaces it. Typing in it, keeping or pinning
// it makes the tab permanent. Pinned tabs lead the strip and survive every
// bulk close.

import { useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import { currentSessions, useStoreSelector } from "../store";
import {
  coldestDesktopTab,
  desktopRootKey,
  type DesktopTabFrecency,
  recordDesktopTabVisit,
  sessionHasDesktopTabWork,
  type WorkingSetTabLike,
} from "./desktopTabWorkingSet";
import { readDualStorage, writeDualStorage } from "../storageCompat";
import { currentDesktopVisitKey, useDesktopVisits } from "./sessionVisits";

export { desktopRootKey } from "./desktopTabWorkingSet";

const STORAGE_KEY = "matrix.desktop.tabs.v1";
const LEGACY_STORAGE_KEY = "cowboy.desktop.tabs.v1";
export const DESKTOP_TAB_LIMIT = 40;
export const DESKTOP_TAB_SHORTCUT_SLOTS = 10;
const CLOSED_LIMIT = 20;
let recentTabVisits: readonly string[] = [];

export interface DesktopTab extends WorkingSetTabLike {
  /** Replaced by the next item opened unless it is kept first. */
  readonly preview: boolean;
}

export interface DesktopTabs {
  readonly tabs: readonly DesktopTab[];
  /** Closed keys, most recent last, for Reopen. */
  readonly closed: readonly string[];
}

export const NO_DESKTOP_TABS: DesktopTabs = { tabs: [], closed: [] };

/** Merge legacy child tabs at the root's slot (or first child's slot).
 * A merged pin takes precedence over preview, and pins retain their group. */
export function normalizeDesktopTabs(
  state: DesktopTabs,
  parents: ReadonlyMap<string, string>,
): DesktopTabs {
  const resolve = (key: string) => desktopRootKey(key, parents);
  if (![...state.tabs.map((tab) => tab.key), ...state.closed].some((key) => resolve(key) !== key))
    return state;
  const groups = new Map<string, DesktopTab[]>();
  for (const tab of state.tabs) {
    const key = resolve(tab.key);
    const group = groups.get(key) ?? [];
    group.push(tab);
    groups.set(key, group);
  }
  const tabs = state.tabs.flatMap((tab) => {
    const key = resolve(tab.key);
    const group = groups.get(key)!;
    if (tab !== (group.find((candidate) => candidate.key === key) ?? group[0])) return [];
    const pinned = group.some((candidate) => candidate.pinned);
    const frecency = [...group].sort((a, b) =>
      (b.frecency?.lastAt ?? 0) - (a.frecency?.lastAt ?? 0))[0]?.frecency;
    return [{ ...tab, key, pinned, preview: !pinned && group.every((candidate) => candidate.preview),
      ...(frecency && { frecency }) }];
  });
  const closed = [...new Set([...state.closed].reverse().map(resolve))].reverse();
  return { tabs: [...tabs.filter((tab) => tab.pinned), ...tabs.filter((tab) => !tab.pinned)], closed };
}

function pinnedCount(tabs: readonly DesktopTab[]): number {
  return tabs.filter((tab) => tab.pinned).length;
}

/** Override the clock or live eviction inputs in deterministic callers. */
interface DesktopTabOpenOptions {
  now?: number;
  currentKey?: string | null;
  activeWorkKeys?: ReadonlySet<string>;
  visits?: readonly string[];
}

function trimOpenTabs(
  tabs: DesktopTab[],
  incomingKey: string,
  currentKey: string | null,
  now: number,
  options: DesktopTabOpenOptions,
): void {
  if (tabs.length <= DESKTOP_TAB_LIMIT) return;
  const activeWork =
    options.activeWorkKeys ??
    new Set(
      currentSessions()
        .filter(sessionHasDesktopTabWork)
        .map((session) => session.id),
    );
  const visits = options.visits ?? [
    ...new Set([
      ...recentTabVisits,
      ...tabs
        .filter((tab) => tab.frecency !== undefined)
        .sort((a, b) => (b.frecency?.lastAt ?? 0) - (a.frecency?.lastAt ?? 0))
        .map((tab) => tab.key),
    ]),
  ];
  while (tabs.length > DESKTOP_TAB_LIMIT) {
    const candidates = tabs
      .filter((tab) => tab.key !== incomingKey)
      .map((tab) => (activeWork.has(tab.key) ? { ...tab, activeWork: true } : tab));
    const cold = coldestDesktopTab(candidates, currentKey, visits, now);
    if (!cold) break; // Never discard a pin or the current tab to enforce the cap.
    tabs.splice(
      tabs.findIndex((tab) => tab.key === cold.key),
      1,
    );
  }
}

function inserted(
  tabs: readonly DesktopTab[],
  tab: DesktopTab,
  after: string | null,
  options: DesktopTabOpenOptions,
  now: number,
  currentFallback: string | null,
): DesktopTab[] {
  const anchor = tabs.findIndex((candidate) => candidate.key === after);
  const at = Math.max(pinnedCount(tabs), anchor === -1 ? tabs.length : anchor + 1);
  const next = [...tabs.slice(0, at), tab, ...tabs.slice(at)];
  const active =
    options.currentKey === undefined
      ? (currentDesktopVisitKey() ?? currentFallback)
      : options.currentKey;
  trimOpenTabs(next, tab.key, active, now, options);
  return next;
}

/** Visit `key`. An existing tab keeps its position; otherwise the preview tab
 * is replaced in place, or a new preview tab opens right of `after`. */
export function withDesktopTab(
  state: DesktopTabs,
  key: string,
  after: string | null = null,
  options: DesktopTabOpenOptions = {},
): DesktopTabs {
  const now = options.now ?? Date.now();
  if (state.tabs.some((tab) => tab.key === key)) {
    if (after === key) return state; // Repeated effects for the same arrival are not visits.
    return {
      ...state,
      tabs: state.tabs.map((tab) =>
        tab.key === key ? { ...tab, frecency: recordDesktopTabVisit(tab.frecency, now) } : tab,
      ),
    };
  }
  const opened: DesktopTab = {
    key,
    pinned: false,
    preview: true,
    frecency: recordDesktopTabVisit(undefined, now),
  };
  const preview = state.tabs.findIndex((tab) => tab.preview);
  if (preview !== -1) {
    return {
      ...state,
      tabs: state.tabs.map((tab, index) => (index === preview ? opened : tab)),
    };
  }
  return { ...state, tabs: inserted(state.tabs, opened, after, options, now, key) };
}

export function keepDesktopTab(state: DesktopTabs, key: string): DesktopTabs {
  if (!state.tabs.some((tab) => tab.key === key && tab.preview)) return state;
  return {
    ...state,
    tabs: state.tabs.map((tab) => (tab.key === key ? { ...tab, preview: false } : tab)),
  };
}

/** Pin to the end of the pinned group, or unpin to the start of the rest. */
export function toggleDesktopTabPin(state: DesktopTabs, key: string): DesktopTabs {
  const tab = state.tabs.find((candidate) => candidate.key === key);
  if (!tab) return state;
  const rest = state.tabs.filter((candidate) => candidate.key !== key);
  const at = pinnedCount(rest);
  const next: DesktopTab = { ...tab, pinned: !tab.pinned, preview: false };
  return { ...state, tabs: [...rest.slice(0, at), next, ...rest.slice(at)] };
}

/** Move within the tab's own group: pinned tabs never mix with the rest. */
export function moveDesktopTab(state: DesktopTabs, key: string, to: number): DesktopTabs {
  const from = state.tabs.findIndex((tab) => tab.key === key);
  if (from === -1) return state;
  const tab = state.tabs[from]!;
  const pinned = pinnedCount(state.tabs);
  const [low, high] = tab.pinned ? [0, pinned - 1] : [pinned, state.tabs.length - 1];
  const target = Math.min(high, Math.max(low, to));
  if (target === from) return state;
  const tabs = state.tabs.filter((candidate) => candidate.key !== key);
  tabs.splice(target, 0, { ...tab, preview: false });
  return { ...state, tabs };
}

export type DesktopTabCloseScope = "one" | "others" | "left" | "right" | "all";

/** The keys a close command removes. Only closing one tab removes a pinned
 * one; every bulk close leaves pinned tabs. */
export function desktopTabsToClose(
  tabs: readonly DesktopTab[],
  key: string,
  scope: DesktopTabCloseScope,
): string[] {
  const at = tabs.findIndex((tab) => tab.key === key);
  if (scope === "one") return at === -1 ? [] : [key];
  return tabs
    .filter((tab, index) => {
      if (tab.pinned) return false;
      if (scope === "all") return true;
      if (at === -1) return false;
      if (scope === "others") return index !== at;
      return scope === "left" ? index < at : index > at;
    })
    .map((tab) => tab.key);
}

export function withoutDesktopTabs(state: DesktopTabs, keys: readonly string[]): DesktopTabs {
  const gone = new Set(keys);
  const removed = state.tabs.filter((tab) => gone.has(tab.key));
  if (removed.length === 0) return state;
  return {
    tabs: state.tabs.filter((tab) => !gone.has(tab.key)),
    closed: [
      ...state.closed.filter((key) => !gone.has(key)),
      ...removed.map((tab) => tab.key),
    ].slice(-CLOSED_LIMIT),
  };
}

/** The tab to show after `closing` are gone: the most recently visited one
 * that remains, else the nearest neighbour of the current tab. */
export function desktopTabAfterClose(
  tabs: readonly DesktopTab[],
  current: string,
  closing: readonly string[],
  visits: readonly string[],
): string | null {
  const gone = new Set(closing);
  if (!gone.has(current)) return current;
  const remaining = tabs.filter((tab) => !gone.has(tab.key));
  if (remaining.length === 0) return null;
  const visited = visits.find((key) => remaining.some((tab) => tab.key === key));
  if (visited) return visited;
  const at = tabs.findIndex((tab) => tab.key === current);
  for (let distance = 1; distance < tabs.length; distance++) {
    for (const index of [at + distance, at - distance]) {
      const tab = tabs[index];
      if (tab && !gone.has(tab.key)) return tab.key;
    }
  }
  return remaining[0]!.key;
}

/** Reopen the most recently closed item that still exists, as a kept tab
 * right of `after`. The preview tab is left alone: reopening is deliberate. */
export function reopenDesktopTab(
  state: DesktopTabs,
  exists: (key: string) => boolean,
  after: string | null = null,
  options: DesktopTabOpenOptions = {},
): { state: DesktopTabs; key: string | null } {
  const closed = [...state.closed];
  while (closed.length > 0) {
    const key = closed.pop()!;
    if (!exists(key) || state.tabs.some((tab) => tab.key === key)) continue;
    const tab: DesktopTab = { key, pinned: false, preview: false };
    return {
      state: {
        closed,
        tabs: inserted(state.tabs, tab, after, options, options.now ?? Date.now(), after),
      },
      key,
    };
  }
  return { state: { ...state, closed }, key: null };
}

/** Tab digits never answer approvals. 0 is the tenth visible slot. */
export function desktopTabAtLeaderSlot(
  tabs: readonly DesktopTab[],
  key: string,
): DesktopTab | null {
  if (!/^[0-9]$/.test(key)) return null;
  return tabs[(Number(key) + DESKTOP_TAB_SHORTCUT_SLOTS - 1) % DESKTOP_TAB_SHORTCUT_SLOTS] ?? null;
}

/** The tab `delta` steps from `current`, wrapping at the ends. */
export function desktopTabStep(
  tabs: readonly DesktopTab[],
  current: string | null,
  delta: number,
): string | null {
  if (tabs.length === 0) return null;
  const at = tabs.findIndex((tab) => tab.key === current);
  if (at === -1) return tabs[delta > 0 ? 0 : tabs.length - 1]!.key;
  return tabs[(at + delta + tabs.length) % tabs.length]!.key;
}

/** Drop tabs whose item is gone (deleted elsewhere). */
export function pruneDesktopTabs(
  state: DesktopTabs,
  exists: (key: string) => boolean,
): DesktopTabs {
  if (state.tabs.every((tab) => exists(tab.key))) return state;
  return { ...state, tabs: state.tabs.filter((tab) => exists(tab.key)) };
}

function parseTabFrecency(value: unknown): DesktopTabFrecency | undefined {
  if (!value || typeof value !== "object") return undefined;
  const visit = value as Partial<DesktopTabFrecency>;
  if (
    typeof visit.score !== "number" ||
    !Number.isFinite(visit.score) ||
    visit.score <= 0 ||
    typeof visit.lastAt !== "number" ||
    !Number.isFinite(visit.lastAt) ||
    visit.lastAt < 0
  ) {
    return undefined;
  }
  return { score: visit.score, lastAt: visit.lastAt };
}

export function parseDesktopTabs(raw: string | null): DesktopTabs {
  try {
    const value = JSON.parse(raw ?? "null") as Partial<DesktopTabs> | null;
    if (!value || !Array.isArray(value.tabs)) return NO_DESKTOP_TABS;
    const seen = new Set<string>();
    const tabs = value.tabs
      .filter(
        (tab): tab is DesktopTab =>
          typeof tab === "object" &&
          tab !== null &&
          typeof tab.key === "string" &&
          typeof tab.pinned === "boolean" &&
          typeof tab.preview === "boolean" &&
          !seen.has(tab.key) &&
          seen.add(tab.key) !== undefined,
      )
      .slice(0, DESKTOP_TAB_LIMIT);
    // Enforce the invariants a hand-edited store could break.
    let preview = false;
    const ordered = [...tabs.filter((tab) => tab.pinned), ...tabs.filter((tab) => !tab.pinned)].map(
      (tab) => {
        const keep = tab.preview && !tab.pinned && !preview;
        preview ||= keep;
        const frecency = parseTabFrecency(tab.frecency);
        return {
          key: tab.key,
          pinned: tab.pinned,
          preview: keep,
          ...(frecency && { frecency }),
        };
      },
    );
    const closed = Array.isArray(value.closed)
      ? value.closed.filter((key): key is string => typeof key === "string").slice(-CLOSED_LIMIT)
      : [];
    return { tabs: ordered, closed };
  } catch {
    return NO_DESKTOP_TABS;
  }
}

let current: DesktopTabs = parseDesktopTabs(readDualStorage(STORAGE_KEY, LEGACY_STORAGE_KEY));
const listeners = new Set<() => void>();

export function desktopTabs(): DesktopTabs {
  return current;
}

export function updateDesktopTabs(update: (state: DesktopTabs) => DesktopTabs): void {
  const next = update(current);
  if (next === current) return;
  current = next;
  writeDualStorage(STORAGE_KEY, JSON.stringify(current));
  for (const listener of listeners) listener();
}

export function useDesktopTabs(): DesktopTabs {
  const visits = useDesktopVisits();
  // Supply the existing Recent history to open-limit eviction, even before
  // the tab strip mounts or when legacy tabs have no persisted scores.
  useLayoutEffect(() => {
    recentTabVisits = visits.map((visit) => visit.key);
  }, [visits]);
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => current,
    () => current,
  );
}

/** Resolve current work from live metadata, not the persisted tab snapshot.
 * Only changes to the open tabs' protection flags invalidate this slice. */
export function useDesktopTabWorkingItems<T extends WorkingSetTabLike>(
  items: readonly T[],
): readonly T[] {
  const working = useStoreSelector(
    (snapshot) =>
      items
        .filter((item) => sessionHasDesktopTabWork(snapshot.sessionsById.get(item.key)))
        .map((item) => item.key),
    (a, b) => a.length === b.length && a.every((key, index) => key === b[index]),
  );
  return useMemo(() => {
    const keys = new Set(working);
    return items.map((item) =>
      keys.has(item.key) && !item.activeWork ? { ...item, activeWork: true } : item,
    );
  }, [items, working]);
}

import {
  pinnedDocId,
  pinnedDocKey,
  workspacePinnedDocAvailable,
  type WorkspacePinnedDocs,
} from "../../pinnedDocs/model";
import { desktopRootKey } from "../desktopTabWorkingSet";
import { isEvalsTabKey } from "../../evals/route";
import { browserIdOf } from "../../standaloneBrowser/route";
import type { SessionMeta } from "../../protocol";
import { eligibleSidebarSession, sidebarParentId } from "../../sessions/sessionChildGroups";
import { managedChildParent } from "../../managedCalls";
import type { DraftMetadata } from "../../documents/model";
import {
  activePaneSurface,
  closePaneTab,
  focusStagePane,
  openPaneTab,
  setTilingPreset,
  visiblePaneSlots,
  type PaneSlotId,
  type StageSurface,
  type TilingState,
  type WorkPaneTab,
} from "../stage/tilingStore";
import { type PromptTarget, writablePromptTarget } from "../stage/promptTargetStore";
import type { JumpLocation } from "../stage/jumplistStore";

export const MAIN_TAB = "main";
export const AGENT_TAB_PREFIX = "agents:";
export const PINNED_AGENT_PREFIX = "agent-pin:";

export function sessionAvailable(session: SessionMeta | undefined): session is SessionMeta {
  return !!session && !session.closing && session.trashed_at_ms === undefined;
}

export function writableSession(session: SessionMeta | undefined): boolean {
  return sessionAvailable(session) && !session.system && managedChildParent(session) === null;
}

export function attachedAgentSession(session: SessionMeta, rootId: string, parents?: ReadonlyMap<string, string>) {
  if (parents) return managedChildParent(session) === null && session.id !== rootId && desktopRootKey(session.id, parents) === rootId;
  return (
    eligibleSidebarSession(session) && !session.sidebar_detached && sidebarParentId(session) === rootId
  );
}

/** An attention jump to an attached child is still an Agents selection,
 * including its existing pin, not a second unrelated work tab. */
export function stageSessionTab(state: TilingState, session: SessionMeta, rootId: string, parents?: ReadonlyMap<string, string>) {
  return attachedAgentSession(session, rootId, parents)
    ? agentTab(state, `session:${session.id}`, { kind: "session", sessionId: session.id })
    : sessionTab(session.id, rootId);
}

export function mainTab(rootId: string): WorkPaneTab {
  return { id: MAIN_TAB, surface: { kind: "session", sessionId: rootId } };
}

export function surfaceKey(surface: StageSurface): string {
  return JSON.stringify([
    surface.kind,
    surface.sessionId ?? null,
    surface.kind === "session" ? null : surface.itemId,
  ]);
}

/** Legacy Review and the task roster have one command/inspector owner. The
 * individual task readers are independent, but a second roster or Review
 * instance would steal the first one's shortcuts. Session readers likewise
 * share a per-session history viewport, so move/focus rather than duplicate. */
function exclusiveSurfaceKey(surface: StageSurface): string {
  if (surface.kind === "pinned_doc") return pinnedDocKey(surface.itemId);
  if (surface.kind === "review" || (surface.kind === "tasks" && surface.itemId === "all"))
    return surface.kind;
  return surfaceKey(surface);
}

export function activeTab(state: TilingState, id = state.focusedPaneId): WorkPaneTab | null {
  const pane = state.slots.find((slot) => slot.id === id);
  return pane?.tabs.find((tab) => tab.id === pane.activeTabId) ?? null;
}

export function initializeStage(state: TilingState, rootId: string | null): TilingState {
  if (!rootId || state.slots.some((slot) => slot.tabs.some((tab) => tab.id === MAIN_TAB)))
    return state;
  return openPaneTab(state, 1, mainTab(rootId));
}

export function showWorkTab(state: TilingState, paneId: PaneSlotId, tab: WorkPaneTab): TilingState {
  const existing = visiblePaneSlots(state).find((slot) => {
    const surface = activePaneSurface(slot);
    return surface && exclusiveSurfaceKey(surface) === exclusiveSurfaceKey(tab.surface);
  });
  const destination = existing?.id ?? paneId;
  // The same child may change from an Agents selection to a pinned tab. Its
  // actual reader is still the same one, with no duplicate viewport.
  return focusStagePane(openPaneTab(state, destination, tab), destination);
}

/** Picking the session that already owns the stage returns to its Main tab,
 * in the visible pane that holds it, or in the focused pane otherwise. Other
 * tabs stay open. */
export function showMainTab(state: TilingState, rootId: string): TilingState {
  if (activeTab(state)?.id === MAIN_TAB) return state;
  const home = visiblePaneSlots(state).find((slot) => slot.tabs.some((tab) => tab.id === MAIN_TAB));
  return showWorkTab(state, home?.id ?? state.focusedPaneId, mainTab(rootId));
}

/** Opening a review from any visible session puts its conversation at the
 * left and the selected document at the right, without closing other tabs.
 * Pin identity, not a path or snapshot revision, owns the persistent tab. */
export function openSessionReviewTab(
  state: TilingState,
  rootId: string,
  session: SessionMeta,
  tab: WorkPaneTab,
  parents?: ReadonlyMap<string, string>,
): TilingState {
  // A folded child keeps its Agents identity (and any existing pin) even
  // when the split is opened from a standalone document, before that child's
  // conversation has ever been selected in the root's work layout.
  const existing = state.slots.flatMap((pane) => pane.tabs).find(
    (candidate) => candidate.surface.kind === "session" && candidate.surface.sessionId === session.id,
  );
  const origin = session.id === rootId || attachedAgentSession(session, rootId, parents)
    ? stageSessionTab(state, session, rootId, parents)
    : existing ?? sessionTab(session.id, rootId);
  let next = setTilingPreset(state, "1x2");
  for (const slot of next.slots) {
    for (const candidate of slot.tabs) {
      if ((surfaceKey(candidate.surface) === surfaceKey(origin.surface) &&
            (slot.id !== 1 || candidate.id !== origin.id)) ||
          (slot.id !== 2 && (candidate.id === tab.id ||
            exclusiveSurfaceKey(candidate.surface) === exclusiveSurfaceKey(tab.surface)))) {
        next = closePaneTab(next, slot.id, candidate.id);
      }
    }
  }
  next = openPaneTab(next, 1, origin);
  return focusStagePane(openPaneTab(next, 2, tab), 2);
}

export function pinnedReviewTab(
  docId: string,
  sessionId: string,
  readingMode: "en" | "bilingual" | "zh" = "en",
  readingRequest?: number,
): WorkPaneTab {
  return { id: pinnedDocKey(docId), surface: { kind: "pinned_doc", itemId: docId, sessionId, readingMode, ...(readingRequest !== undefined ? { readingRequest } : {}) } };
}

export function standaloneStageKey(key: string | null | undefined): boolean {
  return !!pinnedDocId(key) || !!key?.startsWith("draft:") || isEvalsTabKey(key) || !!browserIdOf(key);
}

export function childKeyOf(tab: WorkPaneTab | null): string | null {
  if (!tab) return null;
  const prefix = [AGENT_TAB_PREFIX, PINNED_AGENT_PREFIX].find((p) => tab.id.startsWith(p));
  return prefix ? tab.id.slice(prefix.length) : null;
}

export function agentPinned(state: TilingState, key: string): boolean {
  return state.slots.some((slot) => slot.tabs.some((tab) => tab.id === PINNED_AGENT_PREFIX + key));
}

export function agentTab(state: TilingState, key: string, surface: StageSurface): WorkPaneTab {
  return {
    id: (agentPinned(state, key) ? PINNED_AGENT_PREFIX : AGENT_TAB_PREFIX) + key,
    surface,
  };
}

export function toggleAgentTabPin(state: TilingState, key: string): TilingState {
  const pinned = agentPinned(state, key);
  const from = (pinned ? PINNED_AGENT_PREFIX : AGENT_TAB_PREFIX) + key;
  const to = (pinned ? AGENT_TAB_PREFIX : PINNED_AGENT_PREFIX) + key;
  return {
    ...state,
    slots: state.slots.map((slot) => {
      const tab = slot.tabs.find((candidate) => candidate.id === from);
      if (!tab) return slot;
      return {
        ...slot,
        tabs: slot.tabs
          .filter((candidate) => candidate.id !== to)
          .map((candidate) => (candidate === tab ? { ...tab, id: to } : candidate)),
        activeTabId: slot.activeTabId === from ? to : slot.activeTabId,
      };
    }),
  };
}

export function closeAgentTabs(state: TilingState, keys: ReadonlySet<string>): TilingState {
  for (const slot of state.slots) {
    for (const tab of slot.tabs) {
      const key = childKeyOf(tab);
      if (key && keys.has(key) && !agentPinned(state, key))
        state = closePaneTab(state, slot.id, tab.id);
    }
  }
  return state;
}

export function uniqueVisibleSurfaces(state: TilingState): TilingState {
  const visible = [...visiblePaneSlots(state)].sort(
    (a, b) => Number(b.id === state.focusedPaneId) - Number(a.id === state.focusedPaneId),
  );
  const seen = new Set<string>();
  const hidden = new Set<PaneSlotId>();
  for (const pane of visible) {
    const surface = activePaneSurface(pane);
    if (!surface) continue;
    const key = exclusiveSurfaceKey(surface);
    if (seen.has(key)) hidden.add(pane.id);
    else seen.add(key);
  }
  return hidden.size
    ? {
        ...state,
        slots: state.slots.map((pane) =>
          hidden.has(pane.id) ? { ...pane, activeTabId: null } : pane,
        ),
      }
    : state;
}

/** Targets include open session tabs even behind a document or zoomed away.
 * A reader-only surface never changes the binding. Closing/detaching the
 * last tab for a pinned session invalidates it rather than substituting Main. */
export function projectPromptTargets(
  state: TilingState,
  sessions: ReadonlyMap<string, SessionMeta>,
): PromptTarget[] {
  const seen = new Set<string>();
  const targets: PromptTarget[] = [];
  for (const pane of state.slots) {
    const active = activePaneSurface(pane);
    const surfaces = [active, ...pane.tabs.map((tab) => tab.surface)];
    for (const surface of surfaces) {
      const target = writablePromptTarget(pane.id, surface, (id) =>
        writableSession(sessions.get(id)),
      );
      if (!target || seen.has(target.sessionId)) continue;
      seen.add(target.sessionId);
      targets.push(target);
    }
  }
  return targets;
}

export function observedSessionIds(state: TilingState, promptId?: string): string[] {
  return [
    ...new Set([
      ...visiblePaneSlots(state).flatMap((slot) => {
        const surface = activePaneSurface(slot);
        return surface?.sessionId ? [surface.sessionId] : [];
      }),
      ...(promptId ? [promptId] : []),
    ]),
  ];
}

export function visibleSessionPanes(
  state: TilingState,
  sessions: ReadonlyMap<string, SessionMeta>,
) {
  return visiblePaneSlots(state).flatMap((slot) => {
    const surface = activePaneSurface(slot);
    return surface?.kind === "session" && sessionAvailable(sessions.get(surface.sessionId))
      ? [{ paneId: slot.id, sessionId: surface.sessionId }]
      : [];
  });
}

/** Expand only as far as necessary when opening beside the present reader. */
export function revealSlot(state: TilingState, id: PaneSlotId): TilingState {
  const unzoomed = state.zoomedPaneId === null ? state : { ...state, zoomedPaneId: null };
  if (visiblePaneSlots(unzoomed).some((pane) => pane.id === id)) return unzoomed;
  return setTilingPreset(unzoomed, id === 4 ? "2x2" : id === 3 ? "1+2" : "1x2");
}

export function availableBesideSlot(state: TilingState): PaneSlotId | null {
  const visible = visiblePaneSlots(state);
  const empty = visible.find((pane) => pane.id !== state.focusedPaneId && !pane.activeTabId);
  if (empty) return empty.id;
  // Do not evict an occupied hidden pane to satisfy an attention jump.
  return (
    state.slots.find((pane) => pane.id !== state.focusedPaneId && !pane.activeTabId)?.id ?? null
  );
}

export function sessionTab(sessionId: string, rootId: string): WorkPaneTab {
  return sessionId === rootId
    ? mainTab(rootId)
    : {
        id: `session:${sessionId}`,
        surface: { kind: "session", sessionId },
      };
}

// The jumplist's existing itemId field names a *work tab inside a top item*.
// A root key alone cannot restore a Plan or a child in another slot. Store
// the small descriptor, never content or execution authority.
const LOCATION_PREFIX = "cockpit:";

export function stageLocation(rootKey: string | null, state: TilingState): JumpLocation | null {
  if (!rootKey) return null;
  if (standaloneStageKey(rootKey))
    return {
      itemId: rootKey,
      sessionId: null,
      paneId: null,
      scrollTop: 0,
    };
  const tab = activeTab(state);
  return {
    itemId: LOCATION_PREFIX + JSON.stringify({ rootKey, tab }),
    sessionId: tab?.surface.kind === "session" ? tab.surface.sessionId : null,
    paneId: state.focusedPaneId,
    scrollTop: 0,
  };
}

export function locationItem(
  location: JumpLocation,
): { rootKey: string; tab: WorkPaneTab | null } | null {
  if (location.itemId?.startsWith(LOCATION_PREFIX)) {
    try {
      const value = JSON.parse(location.itemId.slice(LOCATION_PREFIX.length)) as {
        rootKey?: unknown;
        tab?: WorkPaneTab | null;
      };
      if (typeof value.rootKey !== "string" || !value.rootKey) return null;
      const candidate = value.tab;
      if (
        candidate != null &&
        (typeof candidate.id !== "string" ||
          !candidate.surface ||
          !["session", "plan", "review", "doc", "pinned_doc", "draft", "call", "tasks", "artifact"].includes(
            candidate.surface.kind,
          ))
      )
        return null;
      if (candidate) {
        const surface = candidate.surface;
        if (surface.kind === "session") {
          if (
            typeof surface.sessionId !== "string" ||
            !surface.sessionId ||
            surface.sessionId !== location.sessionId
          )
            return null;
        } else if (
          typeof surface.itemId !== "string" ||
          !surface.itemId ||
          typeof surface.sessionId !== "string" ||
          !surface.sessionId ||
          location.sessionId !== null
        )
          return null;
      }
      return { rootKey: value.rootKey, tab: candidate ?? null };
    } catch {
      return null;
    }
  }
  const rootKey = location.sessionId ?? location.itemId;
  return rootKey ? { rootKey, tab: null } : null;
}

/** Previous versions could record a folded conversation as a top item. Keep
 * its inner document/tab identity and scroll position when jumping to it in
 * the real sidebar root. Standalone documents keep their own workspace key. */
export function rootedStageLocation(
  location: JumpLocation,
  parents: ReadonlyMap<string, string>,
): JumpLocation {
  const item = locationItem(location);
  if (!item) return location;
  const rootKey = desktopRootKey(item.rootKey, parents);
  if (rootKey === item.rootKey) return location;
  let tab = item.tab;
  if (tab?.surface.kind === "session" && tab.id === MAIN_TAB)
    tab = sessionTab(tab.surface.sessionId, rootKey);
  else if (!tab && !location.itemId?.startsWith(LOCATION_PREFIX))
    tab = sessionTab(location.sessionId ?? item.rootKey, rootKey);
  return {
    ...location,
    itemId: LOCATION_PREFIX + JSON.stringify({ rootKey, tab }),
    sessionId: tab?.surface.kind === "session" ? tab.surface.sessionId : null,
    paneId: location.paneId ?? 1,
  };
}

export function locationAvailable(
  location: JumpLocation,
  sessions: ReadonlyMap<string, SessionMeta>,
  drafts: readonly DraftMetadata[],
  docs?: WorkspacePinnedDocs,
): boolean {
  const item = locationItem(location);
  if (!item) return false;
  const hasDraft = (id: string) =>
    drafts.some((draft) => draft.id === id && draft.kind === "document" && !draft.deleted);
  const docId = pinnedDocId(item.rootKey);
  if (docId) return !!docs && workspacePinnedDocAvailable(docs, docId);
  if (item.rootKey.startsWith("draft:")) return hasDraft(item.rootKey.slice(6));
  if (!sessionAvailable(sessions.get(item.rootKey))) return false;
  const surface = item.tab?.surface;
  if (surface?.sessionId && !sessionAvailable(sessions.get(surface.sessionId))) return false;
  return surface?.kind !== "draft" || hasDraft(surface.itemId);
}

export function restoreStageLocation(
  state: TilingState,
  location: JumpLocation,
  rootId: string,
  sessions?: ReadonlyMap<string, SessionMeta>,
  parents?: ReadonlyMap<string, string>,
): TilingState {
  const paneId = location.paneId ?? 1;
  const item = locationItem(location);
  if (item?.rootKey !== rootId) return state;
  const next = revealSlot(state, paneId);
  if (!item.tab && location.itemId?.startsWith(LOCATION_PREFIX)) {
    return focusStagePane(
      {
        ...next,
        slots: next.slots.map((slot) =>
          slot.id === paneId ? { ...slot, activeTabId: null } : slot,
        ),
      },
      paneId,
    );
  }
  let tab = item.tab ?? sessionTab(location.sessionId ?? rootId, rootId);
  if (tab.surface.kind === "session" && tab.id === `session:${tab.surface.sessionId}`) {
    const session = sessions?.get(tab.surface.sessionId);
    if (session && attachedAgentSession(session, rootId, parents))
      tab = stageSessionTab(state, session, rootId, parents);
  }
  // Restore the exact slot. If another active slot already shows this
  // reader, the focused destination wins but the other slot keeps its tabs.
  return uniqueVisibleSurfaces(focusStagePane(openPaneTab(next, paneId, tab), paneId));
}

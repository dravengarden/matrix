import { desktopRootKey } from "../desktopTabWorkingSet";
import { useEffect, useMemo, useRef, useState } from "react";
import { usePinnedDocLibrary, useWorkspacePinnedDocs } from "../../pinnedDocs/library";
import { pinnedDocId, pinnedDocKey, type WorkspacePinnedDocs } from "../../pinnedDocs/model";
import type { ReadingMode } from "../docReview/annotations";
import type { DraftFlush } from "../../documents/DraftEditor";
import type { DraftMetadata } from "../../documents/model";
import { documentNotice } from "../../documents/DocumentNotifications";
import type { SessionMeta } from "../../protocol";
import { setSticky } from "../../stickyStore";
import { isDesktopRegionVisible } from "../desktopFocusResolution";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import type { DesktopAttentionNavigation } from "../attention";
import type { StageStore } from "../stage/deviceLocalStore";
import {
  cancelAutoReturn,
  jumpBack,
  jumpForward,
  pushJump,
  type JumpLocation,
} from "../stage/jumplistStore";
import { focusStagePane, type PaneSlotId, type TilingState } from "../stage/tilingStore";
import {
  currentDesktopVisitKey,
  desktopJumplist,
  expectDesktopJumpArrival,
  recordDesktopVisitPosition,
} from "../sessionVisits";
import {
  availableBesideSlot,
  initializeStage,
  locationAvailable,
  locationItem,
  restoreStageLocation,
  rootedStageLocation,
  revealSlot,
  sessionAvailable,
  showWorkTab,
  stageLocation,
  stageSessionTab,
  uniqueVisibleSurfaces,
  openSessionReviewTab,
  standaloneStageKey,
} from "./stageModel";

type LayoutStore = StageStore<TilingState>;

export interface StageNavigationOptions {
  rootKey: string | null;
  parents: ReadonlyMap<string, string>;
  tiling: LayoutStore;
  getLayout: (key: string) => LayoutStore;
  state: TilingState;
  sessions: ReadonlyMap<string, SessionMeta>;
  drafts: readonly DraftMetadata[];
  pinnedDocs?: WorkspacePinnedDocs;
  pick: (id: string, mode?: ReadingMode) => void;
  selectWorkspaceItem: (id: string) => void;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  snapshotPrompt: () => boolean;
}

function paneElement(id: PaneSlotId): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-desktop-stage-pane="${id}"]`);
}

function stageScroller(location: JumpLocation): HTMLElement | null {
  const scope =
    location.paneId !== null
      ? paneElement(location.paneId)
      : document.querySelector("[data-cockpit-standalone]");
  const candidates = scope?.querySelectorAll<HTMLElement>(
    "[data-desktop-transcript-scroller], [data-cockpit-reader-scroll], [data-task-reader-scroll], .cm-scroller",
  );
  if (candidates?.length === 1) return candidates[0] ?? null;
  return [...(candidates ?? [])].find(isDesktopRegionVisible) ?? null;
}

function capture(options: StageNavigationOptions): JumpLocation | null {
  const location = stageLocation(options.rootKey, options.tiling.get());
  if (!location) return null;
  return { ...location, scrollTop: stageScroller(location)?.scrollTop ?? 0 };
}

export function focusWorkSlot(
  slot: PaneSlotId,
  focusRegion: ReturnType<typeof useDesktopWorkspace>["focusRegion"],
) {
  const pane = paneElement(slot);
  const regions = [...(pane?.querySelectorAll<HTMLElement>("[data-desktop-region]") ?? [])].filter(
    isDesktopRegionVisible,
  );
  const region =
    regions.find((candidate) => candidate.hasAttribute("data-desktop-focus-default")) ?? regions[0];
  if (region?.dataset.desktopRegion) {
    focusRegion(region.dataset.desktopRegion, slot);
    return true;
  }
  pane?.focus({ preventScroll: true });
  return false;
}

function sameItem(a: JumpLocation | null, b: JumpLocation | null): boolean {
  return a?.itemId === b?.itemId && a?.paneId === b?.paneId && a?.sessionId === b?.sessionId;
}

/** Capture the signed offset at a navigation gesture. MRU arrival stays
 * owned by App, but stage/tab moves and Back/Forward share its jumplist. */
export function useStageNavigation(options: StageNavigationOptions) {
  const workspace = useDesktopWorkspace();
  const sidebarDocs = usePinnedDocLibrary();
  const pinnedDocs = useWorkspacePinnedDocs(sidebarDocs);
  const live = useRef<StageNavigationOptions>({ ...options, pinnedDocs });
  live.current = { ...options, pinnedDocs };
  const workspaceRef = useRef(workspace);
  workspaceRef.current = workspace;
  const epoch = useRef(0);
  const frame = useRef(0);
  const pendingScroll = useRef<{ location: JumpLocation; epoch: number } | null>(null);
  const [registeredJump, setRegisteredJump] = useState(0);
  const location = useMemo(
    () => stageLocation(options.rootKey, options.state),
    [options.rootKey, options.state],
  );
  const history = desktopJumplist();
  const cancelPending = () => {
    epoch.current += 1;
    pendingScroll.current = null;
    cancelAnimationFrame(frame.current);
    history.update(cancelAutoReturn);
  };
  const captureLocation = () => capture(live.current);
  function manualUpdate(reduce: (state: TilingState) => TilingState) {
    const current = live.current;
    const previous = capture(current);
    cancelPending();
    const state = current.tiling.update((previous) => uniqueVisibleSurfaces(reduce(previous)));
    const next = stageLocation(current.rootKey, state);
    if (previous && !sameItem(previous, next)) history.update((value) => pushJump(value, previous));
  }
  function pick(key: string, forceRoute = false, mode?: ReadingMode) {
    const current = live.current;
    cancelPending();
    if (key === current.rootKey) return;
    if (!current.snapshotPrompt()) {
      documentNotice("Finish composing before changing sessions.");
      return;
    }
    const origin = capture(current);
    if (origin && current.rootKey) recordDesktopVisitPosition(current.rootKey, origin);
    pickStageRoute(current, key, forceRoute, manualUpdate, mode);
  }
  function focusPane(paneId: PaneSlotId) {
    const current = live.current;
    if (paneId === current.tiling.get().focusedPaneId) return;
    manualUpdate((state) => focusStagePane(state, paneId));
  }
  const focusSlot = (paneId: PaneSlotId) => scheduleSlotFocus(paneId, live, epoch, workspaceRef);
  async function navigateTop(key: string, prepare?: () => void): Promise<boolean> {
    const current = live.current;
    const started = ++epoch.current;
    if (key !== current.rootKey && !current.snapshotPrompt()) return false;
    if (current.rootKey?.startsWith("draft:") && key !== current.rootKey)
      await current.draftBeforeLeave.current();
    if (epoch.current !== started || live.current.rootKey !== current.rootKey) return false;
    prepare?.();
    if (key !== current.rootKey) {
      expectDesktopJumpArrival(key);
      current.selectWorkspaceItem(key);
    }
    return true;
  }
  const openSession: DesktopAttentionNavigation["openSession"] = (
    sessionId,
    _requestKey,
    newPane,
  ) => openAttentionSession(live.current, sessionId, newPane, navigateTop, focusSlot);
  async function restoreLocation(destination: JumpLocation) {
    const current = live.current;
    const rooted = rootedStageLocation(destination, current.parents);
    if (!locationAvailable(rooted, current.sessions, current.drafts, current.pinnedDocs)) return false;
    const item = locationItem(rooted)!;
    return navigateTop(item.rootKey, () => {
      let arrival = rooted;
      if (!standaloneStageKey(item.rootKey)) {
        const state = current
          .getLayout(item.rootKey)
          .update((state) => restoreStageLocation(state, rooted, item.rootKey, current.sessions, current.parents));
        arrival = { ...(stageLocation(item.rootKey, state) ?? rooted), scrollTop: rooted.scrollTop };
      }
      pendingScroll.current = { location: arrival, epoch: epoch.current };
      setRegisteredJump((n) => n + 1);
    });
  }
  const jump = (direction: -1 | 1) =>
    navigateJumplist(live.current, history, cancelPending, restoreLocation, direction);
  useRestoreScroll(
    live,
    pendingScroll,
    epoch,
    frame,
    registeredJump,
    options.rootKey,
    location?.itemId ?? null,
    location?.paneId ?? null,
    workspaceRef,
  );
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  // A legacy MRU entry can be captured by the hub just before a stage action.
  // Replace its coarse root location with the actual selected tab on arrival.
  useEffect(() => {
    if (options.rootKey && currentDesktopVisitKey() === options.rootKey) {
      const key = options.rootKey;
      const raf = requestAnimationFrame(() => {
        const current = capture(live.current);
        if (current) recordDesktopVisitPosition(key, current);
      });
      return () => cancelAnimationFrame(raf);
    }
    return undefined;
  }, [options.rootKey, options.state]);

  const navigation: DesktopAttentionNavigation = {
    location,
    captureLocation,
    openSession,
    restoreLocation,
    canOpenInPane:
      !standaloneStageKey(options.rootKey) &&
      options.rootKey !== null &&
      !options.sessions.get(options.rootKey)?.system &&
      availableBesideSlot(options.state) !== null,
    focusRequest: (key, sessionId) => focusStageApproval(live, key, sessionId),
    locationLabel: (target) => stageLocationLabel(live.current, target),
  };
  return {
    navigation,
    pick,
    manualUpdate,
    focusPane,
    focusSlot,
    jump,
    cancelPending,
    ...stageReviewOpeners(live, pick, navigateTop, manualUpdate, focusSlot),
  };
}

/** Both routes fence async reader completions against the actual current
 * root. Only the explicit work-review route changes the owning pane layout. */
function stageReviewOpeners(
  live: React.RefObject<StageNavigationOptions>,
  pick: (key: string, forceRoute?: boolean, mode?: ReadingMode) => void,
  navigateTop: (key: string, prepare?: () => void) => Promise<boolean>,
  manualUpdate: (reduce: (state: TilingState) => TilingState) => void,
  focusSlot: (id: PaneSlotId) => void,
) {
  const openWithSession = (sessionId: string, tab: import("../stage/tilingStore").WorkPaneTab) =>
    openSessionWithReview(live.current, sessionId, tab, navigateTop, manualUpdate, focusSlot);
  /** The session's own view, in its focused pane, keeping its layout and
   * Prompt: the review is one more tab of that session, never a split. */
  const openReviewInSession = (sessionId: string, tab: import("../stage/tilingStore").WorkPaneTab) =>
    openSessionWithReview(live.current, sessionId, tab, navigateTop, manualUpdate, focusSlot, true);
  const openPinnedDocHere = (
    expectedRoot: string,
    sessionId: string,
    id: string,
    mode?: ReadingMode,
  ) => {
    const current = live.current;
    if (current.rootKey !== expectedRoot || !sessionAvailable(current.sessions.get(sessionId)))
      return;
    pick(pinnedDocKey(id), false, mode ?? "en");
  };
  const openReviewHere = (
    expectedRoot: string,
    sessionId: string,
    tab: import("../stage/tilingStore").WorkPaneTab,
  ) => {
    const current = live.current;
    const session = current.sessions.get(sessionId);
    if (current.rootKey !== expectedRoot || !sessionAvailable(session)) return;
    const owner = desktopRootKey(sessionId, current.parents);
    if (owner !== sessionId && owner !== expectedRoot) {
      void openWithSession(sessionId, tab).catch((error: Error) => documentNotice(error.message));
      return;
    }
    manualUpdate((state) =>
      openSessionReviewTab(state, expectedRoot, session, tab, current.parents),
    );
    focusSlot(2);
  };
  return { openWithSession, openReviewInSession, openReviewHere, openPinnedDocHere };
}

function scheduleSlotFocus(
  paneId: PaneSlotId,
  live: React.MutableRefObject<StageNavigationOptions>,
  epoch: React.MutableRefObject<number>,
  workspaceRef: React.MutableRefObject<ReturnType<typeof useDesktopWorkspace>>,
) {
  // A lazy Code or document reader may commit after the first frame.
  // Keep the exact tab/slot intent, and never steal a later user focus.
  const expected = capture(live.current);
  const generation = epoch.current;
  const origin = document.activeElement;
  const focus = (remaining: number) => {
    const current = live.current;
    if (
      generation !== epoch.current ||
      current.tiling.get().focusedPaneId !== paneId ||
      !sameItem(expected, capture(current))
    )
      return;
    const active = document.activeElement;
    if (
      remaining < 60 &&
      active !== origin &&
      active !== document.body &&
      !paneElement(paneId)?.contains(active)
    )
      return;
    if (!focusWorkSlot(paneId, workspaceRef.current.focusRegion) && remaining > 0)
      requestAnimationFrame(() => focus(remaining - 1));
  };
  requestAnimationFrame(() => focus(60));
}

async function openSessionWithReview(
  current: StageNavigationOptions,
  sessionId: string,
  tab: import("../stage/tilingStore").WorkPaneTab,
  navigateTop: (key: string, prepare?: () => void) => Promise<boolean>,
  manualUpdate: (reduce: (state: TilingState) => TilingState) => void,
  focusSlot: (paneId: PaneSlotId) => void,
  inPlace = false,
) {
  const session = current.sessions.get(sessionId);
  if (!sessionAvailable(session)) return false;
  const owner = desktopRootKey(sessionId, current.parents);
  if (!sessionAvailable(current.sessions.get(owner))) return false;
  const open = (state: TilingState) =>
    inPlace
      ? uniqueVisibleSurfaces(showWorkTab(state, state.focusedPaneId, tab))
      : openSessionReviewTab(state, owner, session, tab, current.parents);
  if (current.rootKey === owner) {
    let pane: PaneSlotId = 2;
    manualUpdate((state) => {
      const next = open(state);
      pane = next.focusedPaneId;
      return next;
    });
    focusSlot(inPlace ? pane : 2);
    return true;
  }
  return navigateTop(owner, () => { current.getLayout(owner).update(open); });
}

function pickStageRoute(
  current: StageNavigationOptions,
  key: string,
  forceRoute: boolean,
  manualUpdate: (reduce: (state: TilingState) => TilingState) => void,
  mode?: ReadingMode,
) {
  const root = desktopRootKey(key, current.parents);
  const child = current.sessions.get(key);
  if (forceRoute || root === key || !child) {
    current.pick(key, mode);
    return;
  }
  const selectChild = (state: TilingState) =>
    uniqueVisibleSurfaces(showWorkTab(
      state, state.focusedPaneId, stageSessionTab(state, child, root, current.parents),
    ));
  if (root === current.rootKey) manualUpdate(selectChild);
  else {
    current.getLayout(root).update(selectChild);
    current.pick(root);
  }
}

async function openAttentionSession(
  current: StageNavigationOptions,
  sessionId: string,
  newPane: boolean,
  navigateTop: (key: string, prepare?: () => void) => Promise<boolean>,
  focusSlot: (paneId: PaneSlotId) => void,
): Promise<boolean> {
  const session = current.sessions.get(sessionId);
  if (!sessionAvailable(session)) return false;
  const owner = desktopRootKey(sessionId, current.parents);
  if (
    (owner === sessionId || owner === current.rootKey) &&
    current.rootKey &&
    !standaloneStageKey(current.rootKey) &&
    !current.sessions.get(current.rootKey)?.system
  ) {
    const rootKey = current.rootKey;
    const state = current.tiling.get();
    const slot = newPane ? availableBesideSlot(state) : state.focusedPaneId;
    if (slot !== null) {
      current.tiling.update((previous) =>
        uniqueVisibleSurfaces(
          showWorkTab(
            revealSlot(previous, slot),
            slot,
            stageSessionTab(previous, session, rootKey, current.parents),
          ),
        ),
      );
      focusSlot(current.tiling.get().focusedPaneId);
      return true;
    }
  }
  return navigateTop(owner, () => {
    const store = current.getLayout(owner);
    store.update((state) =>
      showWorkTab(
        initializeStage(state, owner),
        state.focusedPaneId,
        stageSessionTab(state, session, owner, current.parents),
      ),
    );
  });
}

function navigateJumplist(
  current: StageNavigationOptions,
  history: ReturnType<typeof desktopJumplist>,
  cancelPending: () => void,
  restoreLocation: (destination: JumpLocation) => Promise<boolean>,
  direction: -1 | 1,
) {
  const from = capture(current);
  if (!from) return;
  cancelPending();
  const available = (candidate: JumpLocation) =>
    locationAvailable(rootedStageLocation(candidate, current.parents), current.sessions, current.drafts, current.pinnedDocs);
  const result =
    direction === -1
      ? jumpBack(history.get(), from, available)
      : jumpForward(history.get(), from, available);
  if (!result.location) {
    history.update(() => result.state);
    return;
  }
  const destination = result.location;
  void restoreLocation(destination)
    .then((restored) => {
      if (restored) history.update(() => result.state);
    })
    .catch((error: Error) => documentNotice(error.message));
}

function stageLocationLabel(options: StageNavigationOptions, target: JumpLocation): string {
  const key = locationItem(target)?.rootKey;
  return (
    (target.sessionId && options.sessions.get(target.sessionId)?.title) ||
    (key && options.sessions.get(key)?.title) ||
    options.pinnedDocs?.get(pinnedDocId(key) ?? "")?.title ||
    options.drafts.find((draft) => key === `draft:${draft.id}`)?.title ||
    "previous item"
  );
}

function approvalDomRequest(key: string): string {
  try {
    const [identity, revision] = JSON.parse(key);
    const [kind, , requestId] = JSON.parse(identity);
    if (kind === "permission" && typeof revision === "number") return `${requestId}:${revision}`;
    if (kind === "call" && typeof revision === "string") {
      const [promptRevision, requestIds] = JSON.parse(revision);
      return `${promptRevision ?? 0}:${(requestIds ?? []).join(",")}`;
    }
  } catch {
    /* unavailable requests carry their own key */
  }
  return key;
}

function focusStageApproval(
  live: React.RefObject<StageNavigationOptions>,
  key: string,
  sessionId: string,
) {
  const request = approvalDomRequest(key);
  const focus = (frames: number) => {
    if (capture(live.current)?.sessionId !== sessionId) return;
    const hosts = document.querySelectorAll<HTMLElement>(
      `[data-desktop-approval-dock][data-approval-session="${CSS.escape(sessionId)}"]`,
    );
    const host = [...hosts].find(
      (node) => node.dataset.approvalRequest === request && isDesktopRegionVisible(node),
    );
    const button = host?.querySelector<HTMLElement>("button:not(:disabled)");
    if (button) button.focus({ preventScroll: true });
    else if (frames > 0) requestAnimationFrame(() => focus(frames - 1));
  };
  requestAnimationFrame(() => focus(12));
}

function useRestoreScroll(
  live: React.RefObject<StageNavigationOptions>,
  pending: React.MutableRefObject<{ location: JumpLocation; epoch: number } | null>,
  epoch: React.RefObject<number>,
  frame: React.MutableRefObject<number>,
  registeredJump: number,
  rootKey: string | null,
  itemId: string | null,
  paneId: PaneSlotId | null,
  workspace: React.RefObject<ReturnType<typeof useDesktopWorkspace>>,
) {
  useEffect(() => {
    const request = pending.current;
    if (!request || locationItem(request.location)?.rootKey !== rootKey) return;
    const expected = request.location;
    pending.current = null;
    if (expected.sessionId && expected.scrollTop !== 0) setSticky(expected.sessionId, false);
    const retry = (remaining: number) => {
      if (
        epoch.current !== request.epoch ||
        stageLocation(live.current.rootKey, live.current.tiling.get())?.itemId !== itemId ||
        stageLocation(live.current.rootKey, live.current.tiling.get())?.paneId !== paneId
      )
        return;
      const scroller = stageScroller(expected);
      if (scroller) {
        scroller.scrollTop = expected.scrollTop;
        if (Math.abs(scroller.scrollTop - expected.scrollTop) < 1 || remaining === 0) {
          if (expected.paneId !== null)
            focusWorkSlot(expected.paneId, workspace.current.focusRegion);
          else
            workspace.current.focusRegion(
              pinnedDocId(locationItem(expected)?.rootKey) ? "cockpit.doc" : "prompt.composer",
            );
          return;
        }
      }
      if (remaining > 0) frame.current = requestAnimationFrame(() => retry(remaining - 1));
    };
    frame.current = requestAnimationFrame(() => retry(180));
    return () => cancelAnimationFrame(frame.current);
  }, [registeredJump, rootKey, itemId, paneId, live, pending, epoch, frame, workspace]);
}

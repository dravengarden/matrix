import { getVimSetting } from "../vimSetting";
import { preloadDesktopVimRuntime } from "./vim/runtimeLoader";
import { presentUiResponse } from "@cowboy/app-shell";
import { isDesktopSplitterId } from "./desktopSplitterKeyboard";
import { activeDesktopComposerScope } from "./editorInsert";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { paneChromeOwnsFocus, verticalWorkspaceRegion } from "./verticalWorkspaceRegion";
import {
  desktopPointerLeftComposer,
  desktopPointerLeftRegion,
  desktopRegionFromPointerTarget,
} from "./desktopComposerOwnership";
import {
  isDesktopRegionVisible,
  resolvePaneEntryRegion,
  resolveVisiblePointerRegion,
  resolveVisibleRegionElement,
  stagePaneId,
} from "./desktopFocusResolution";
import type { PaneSlotId } from "./stage/tilingStore";
import {
  composerEditableFocusTarget,
  DESKTOP_EXCLUSIVE_LAYER_SELECTOR,
} from "./commands/desktopKeyOwnership";
import {
  restoreLegacyCollapsedPane,
  useDesktopPaneCollapseActions,
  useDesktopCollapsedPanes,
  type DesktopCollapsedPanes,
} from "./stage/legacyPaneCollapse";

export type DesktopPane = "sessions" | "prompt" | "conversation";
export type WorkspaceMode = "normal" | "search" | "command";
export type DesktopSplitterId = "sessions-prompt" | "prompt-conversation" | "review-navigator";

interface DesktopWorkspaceContextValue {
  focusedPane: DesktopPane;
  focusedRegion: string | null;
  focusPane: (pane: DesktopPane) => void;
  focusRegion: (region: string, paneId?: PaneSlotId) => void;
  focusAdjacentPane: (delta: -1 | 1) => void;
  focusAdjacentRegion: (delta: -1 | 1) => void;
  cycleRegion: () => void;
  mode: WorkspaceMode;
  setMode: (mode: WorkspaceMode) => void;
  selectedSplitter: DesktopSplitterId | null;
  setSelectedSplitter: (splitter: DesktopSplitterId | null) => void;
  collapsedPanes: DesktopCollapsedPanes;
  /** Collapse or restore a pane, keeping keyboard focus on a visible pane. */
  togglePane: (pane: DesktopPane) => void;
  /** Zoom the focused work pane to full width, or restore the prior layout. */
  toggleZoom: (sessionPage: boolean) => void;
  /** Restore Sessions, Prompt and Conversation and clear any zoom snapshot. */
  expandAllPanes: () => void;
}

const PANE_FALLBACK_REGION: Record<DesktopPane, string> = {
  sessions: "sessions.list",
  prompt: "prompt.composer",
  conversation: "conversation.transcript",
};

/** Run after React has committed a layout change and the browser laid it out. */
function afterLayout(action: () => void): void {
  requestAnimationFrame(() => requestAnimationFrame(action));
}

export const DesktopWorkspaceContext = createContext<DesktopWorkspaceContextValue | null>(null);

function paneFromTarget(target: EventTarget | null): DesktopPane | null {
  if (!(target instanceof Element)) return null;
  const value = target.closest<HTMLElement>("[data-desktop-pane]")?.dataset.desktopPane;
  return value === "sessions" || value === "prompt" || value === "conversation" ? value : null;
}

/** Strictly maintain the single-focus invariant across visible Desktop regions. */
function markFocusedRegion(region: string | null, target?: EventTarget | null): HTMLElement | null {
  const preferred =
    target instanceof Element ? target.closest<HTMLElement>("[data-desktop-region]") : null;
  const targetEl =
    preferred && preferred.dataset.desktopRegion === region && isDesktopRegionVisible(preferred)
      ? preferred
      : region
        ? resolveVisibleRegionElement(region)
        : null;
  for (const element of document.querySelectorAll<HTMLElement>("[data-desktop-region]")) {
    if (element === targetEl) {
      if (element.dataset.desktopFocused !== "true") element.dataset.desktopFocused = "true";
    } else if (element.dataset.desktopFocused !== undefined) {
      delete element.dataset.desktopFocused;
    }
  }
  return targetEl;
}

function syncDesktopPaneChrome(focusedPane: DesktopPane, focusedRegion: string | null): void {
  const scope = document.querySelector("[data-desktop-workspace-root]") ?? document;
  const region = focusedRegion ? resolveVisibleRegionElement(focusedRegion, scope) : null;
  const focusHost = region?.closest("[data-desktop-pane]");
  for (const element of scope.querySelectorAll<HTMLElement>("[data-desktop-pane]")) {
    const pane = element.dataset.desktopPane;
    if (pane === "sessions" || pane === "prompt" || pane === "conversation") {
      if (
        paneChromeOwnsFocus(focusedPane, focusedRegion, pane) &&
        (!focusHost || focusHost === element)
      ) {
        if (element.dataset.desktopPaneFocused !== "true") {
          element.dataset.desktopPaneFocused = "true";
        }
      } else if (element.dataset.desktopPaneFocused !== undefined) {
        delete element.dataset.desktopPaneFocused;
      }
    }
  }
}

export function focusElement(element: HTMLElement | null): void {
  if (!element) return;
  const collapsedToggle = element.querySelector<HTMLElement>(
    "button[aria-label='Expand plan'], button[aria-label='expand']",
  );
  if (collapsedToggle) {
    collapsedToggle.click();
    requestAnimationFrame(() => focusElement(element));
    return;
  }
  const preferred = element.querySelector<HTMLElement>("[data-desktop-focus-default]");
  const currentItem = element.querySelector<HTMLElement>(
    "[data-desktop-item][data-desktop-current='true']",
  );
  const preferredItem = element.querySelector<HTMLElement>(
    "[data-desktop-item][data-desktop-preferred='true']",
  );
  const firstItem = element.querySelector<HTMLElement>("[data-desktop-item]");
  const composerScope =
    element.dataset.desktopRegion === "prompt.composer"
      ? activeDesktopComposerScope(element)
      : null;
  const composerCommandSink =
    composerScope?.querySelector<HTMLElement>("[data-vim-command-sink]") ?? null;
  const composer = composerScope
    ? composerEditableFocusTarget(composerScope, composerCommandSink)
    : null;
  const planToggle =
    element.dataset.desktopRegion === "prompt.plan"
      ? element.querySelector<HTMLElement>(
          "button[aria-label='Expand plan'], button[aria-label='Collapse plan']",
        )
      : null;
  (
    composer ??
    composerCommandSink ??
    currentItem ??
    preferredItem ??
    preferred ??
    firstItem ??
    planToggle ??
    element
  ).focus({
    preventScroll: true,
  });
  element.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function useDesktopWorkspaceFocus() {
  const [focusedPane, setFocusedPane] = useState<DesktopPane>("prompt");
  const [focusedRegion, setFocusedRegion] = useState<string | null>("prompt.composer");
  const [mode, setMode] = useState<WorkspaceMode>("normal");
  const [selectedSplitter, setSelectedSplitter] = useState<DesktopSplitterId | null>(null);
  const collapsedPanes = useDesktopCollapsedPanes();
  const focusedPaneRef = useRef(focusedPane);
  focusedPaneRef.current = focusedPane;
  const focusedRegionRef = useRef(focusedRegion);
  focusedRegionRef.current = focusedRegion;
  const lastRegionByPaneRef = useRef<Partial<Record<DesktopPane, string>>>({});

  const resolveEntry = useCallback(
    (pane: DesktopPane): string =>
      resolvePaneEntryRegion(pane, lastRegionByPaneRef.current[pane]) ?? PANE_FALLBACK_REGION[pane],
    [],
  );

  const restoreCollapsedPane = restoreLegacyCollapsedPane;

  const focusRegion = useCallback(
    (region: string, paneId?: PaneSlotId): void => {
      const element = resolveVisibleRegionElement(region, document, paneId);
      const legacyPane = region.startsWith("sessions.")
        ? "sessions"
        : region.startsWith("prompt.")
          ? "prompt"
          : /^(conversation|review|tasks)\./.test(region)
            ? "conversation"
            : null;
      const pane = paneFromTarget(element) ?? legacyPane;
      if (restoreCollapsedPane(pane)) {
        afterLayout(() => focusRegion(region, paneId));
        return;
      }
      if (!element) return;
      if (pane) {
        setFocusedPane(pane);
        if (region !== "topbar.controls") lastRegionByPaneRef.current[pane] = region;
      }
      setFocusedRegion(region);
      markFocusedRegion(region, element);
      syncDesktopPaneChrome(pane ?? focusedPaneRef.current, region);
      focusElement(element);
    },
    [restoreCollapsedPane],
  );

  const focusPane = useCallback(
    (pane: DesktopPane): void => {
      if (restoreCollapsedPane(pane)) {
        afterLayout(() => focusPane(pane));
        return;
      }
      setFocusedPane(pane);
      const targetRegion = resolvePaneEntryRegion(pane, lastRegionByPaneRef.current[pane]);
      const regionEl = targetRegion ? resolveVisibleRegionElement(targetRegion) : null;
      if (targetRegion && regionEl) {
        lastRegionByPaneRef.current[pane] = targetRegion;
        setFocusedRegion(targetRegion);
        markFocusedRegion(targetRegion, regionEl);
        syncDesktopPaneChrome(pane, targetRegion);
        focusElement(regionEl);
      } else {
        const paneElement = document.querySelector<HTMLElement>(`[data-desktop-pane="${pane}"]`);
        syncDesktopPaneChrome(pane, null);
        focusElement(paneElement ?? null);
      }
    },
    [restoreCollapsedPane],
  );

  const focusAdjacentPane = useCallback(
    (delta: -1 | 1): void => {
      const order: DesktopPane[] = ["sessions", "prompt", "conversation"];
      const available = order.filter(
        (pane) => !collapsedPanes[pane] && document.querySelector(`[data-desktop-pane="${pane}"]`),
      );
      if (available.length === 0) return;
      const current = Math.max(0, available.indexOf(focusedPane));
      focusPane(available[(current + delta + available.length) % available.length] as DesktopPane);
    },
    [collapsedPanes, focusPane, focusedPane],
  );

  const { togglePane, toggleZoom, expandAllPanes } = useDesktopPaneCollapseActions(
    focusedPaneRef,
    resolveEntry,
    focusRegion,
  );

  const focusAdjacentRegion = useCallback(
    (delta: -1 | 1): void => {
      const next =
        focusedRegion === "topbar.controls" && delta === 1
          ? resolveEntry(focusedPane)
          : verticalWorkspaceRegion(focusedPane, focusedRegion, delta);
      if (next && resolveVisibleRegionElement(next)) {
        focusRegion(next);
      }
    },
    [focusRegion, focusedPane, focusedRegion, resolveEntry],
  );

  const cycleRegion = useCallback((): void => {
    const regions = [...document.querySelectorAll<HTMLElement>("[data-desktop-region]")].filter(
      (element) => isDesktopRegionVisible(element),
    );
    if (regions.length === 0) return;
    const current = Math.max(
      0,
      regions.findIndex(
        (element) =>
          element.dataset.desktopFocused === "true" ||
          (element.dataset.desktopRegion === focusedRegion &&
            element.contains(document.activeElement)),
      ),
    );
    const next = regions[(current + 1) % regions.length];
    if (next?.dataset.desktopRegion) focusRegion(next.dataset.desktopRegion, stagePaneId(next));
  }, [focusRegion, focusedRegion]);

  return {
    focusedPane,
    setFocusedPane,
    focusedRegion,
    setFocusedRegion,
    mode,
    setMode,
    selectedSplitter,
    setSelectedSplitter,
    collapsedPanes,
    focusedPaneRef,
    focusedRegionRef,
    lastRegionByPaneRef,
    focusPane,
    focusRegion,
    focusAdjacentPane,
    focusAdjacentRegion,
    cycleRegion,
    togglePane,
    toggleZoom,
    expandAllPanes,
  };
}

function useDesktopWorkspaceFocusSync(state: ReturnType<typeof useDesktopWorkspaceFocus>): void {
  const {
    focusedPane,
    focusedRegion,
    focusedPaneRef,
    focusedRegionRef,
    lastRegionByPaneRef,
    setFocusedPane,
    setFocusedRegion,
    selectedSplitter,
    setSelectedSplitter,
    collapsedPanes,
  } = state;
  useEffect(() => {
    const syncPane = (event: Event): void => {
      // Exclusive overlays must not move focus ownership underneath them.
      if (event.target instanceof Element && event.target.closest(DESKTOP_EXCLUSIVE_LAYER_SELECTOR))
        return;
      // Layer T-Action is a Portal, not a pane. Its pointer targets preserve
      // the persistent item's focus until their actual row action runs.
      // Likewise which-key's clickable Normal commands target the cursor,
      // not their portaled button. Blurring here would invalidate that
      // command's row scope before its click.
      if (
        event.target instanceof Element &&
        event.target.closest("[data-ui-context-dock], [data-desktop-leader-menu] [data-leader-normal-command]")
      )
        return;
      if (event.type === "pointerdown" && event.target instanceof Element) {
        const splitter =
          event.target.closest<HTMLElement>("[data-desktop-splitter]")?.dataset.desktopSplitter;
        setSelectedSplitter(isDesktopSplitterId(splitter) ? splitter : null);
      }
      // Clicking controls inside the Cockpit top bar (tabs, sidebar toggle,
      // layout/settings menus) should run their action without trapping region
      // focus on `topbar.controls` or painting a bar-wide focus frame.
      if (
        event.type === "pointerdown" &&
        event.target instanceof Element &&
        event.target.closest("[data-cockpit-topbar]") !== null
      ) {
        return;
      }
      const pane = paneFromTarget(event.target);
      if (pane) setFocusedPane(pane);
      const region =
        resolveVisiblePointerRegion(event.target, lastRegionByPaneRef.current) ??
        desktopRegionFromPointerTarget(event.target);
      if (
        event.type === "pointerdown" &&
        (desktopPointerLeftComposer(event.target, document.activeElement) ||
          desktopPointerLeftRegion(event.target, document.activeElement))
      ) {
        const clickedFocusable =
          event.target instanceof Element
            ? event.target.closest<HTMLElement>(
                "button, a, input, textarea, select, [href], [contenteditable='true']",
              )
            : null;
        if (!clickedFocusable && region) {
          const regionElement = resolveVisibleRegionElement(region);
          if (regionElement) focusElement(regionElement);
        } else if (document.activeElement instanceof HTMLElement) {
          document.activeElement.blur();
        }
      }
      if (region) {
        if (pane && region !== "topbar.controls") lastRegionByPaneRef.current[pane] = region;
        setFocusedRegion(region);
        markFocusedRegion(region, event.target);
      }
      if (pane || region === "topbar.controls") {
        const nextPane = pane ?? focusedPaneRef.current;
        const nextRegion = region === "topbar.controls" ? "topbar.controls" : region;
        if (
          nextPane !== focusedPaneRef.current ||
          nextRegion === "topbar.controls" ||
          focusedRegionRef.current === "topbar.controls"
        ) {
          syncDesktopPaneChrome(nextPane, nextRegion);
        }
      }
    };
    document.addEventListener("pointerdown", syncPane, true);
    document.addEventListener("focusin", syncPane, true);
    return () => {
      document.removeEventListener("pointerdown", syncPane, true);
      document.removeEventListener("focusin", syncPane, true);
    };
  }, []);

  useEffect(() => {
    if (selectedSplitter === null) return undefined;
    const frame = requestAnimationFrame(() => {
      const splitter = document.querySelector<HTMLElement>(
        `[data-desktop-splitter="${CSS.escape(selectedSplitter)}"]`,
      );
      if (!splitter || splitter.offsetParent === null) setSelectedSplitter(null);
    });
    return (): void => cancelAnimationFrame(frame);
  }, [collapsedPanes, selectedSplitter]);

  useEffect(() => {
    const syncMountedWorkspace = (): boolean => {
      syncDesktopPaneChrome(focusedPane, focusedRegion);
      const focusedElement = markFocusedRegion(focusedRegion);
      if (!focusedElement) return false;
      if (
        focusedElement.dataset.desktopRegion === "prompt.composer" &&
        !focusedElement.querySelector(
          "[data-vim-command-sink], .cm-content[contenteditable='true']",
        )
      ) {
        return false;
      }
      if (document.activeElement === document.body) focusElement(focusedElement);
      return true;
    };

    if (syncMountedWorkspace()) return undefined;
    const root = document.getElementById("root") ?? document.body;
    const observer = new MutationObserver(() => {
      if (syncMountedWorkspace()) observer.disconnect();
    });
    observer.observe(root, { childList: true, subtree: true });
    return (): void => observer.disconnect();
  }, [focusedPane, focusedRegion]);
}

function useWorkspaceActions(state: ReturnType<typeof useDesktopWorkspaceFocus>) {
  const latest = useRef(state);
  latest.current = state;
  const actions = useMemo<DesktopWorkspaceActions>(
    () => ({
      focusPane: (...args) => latest.current.focusPane(...args),
      focusRegion: (...args) => latest.current.focusRegion(...args),
      focusAdjacentPane: (...args) => latest.current.focusAdjacentPane(...args),
      focusAdjacentRegion: (...args) => latest.current.focusAdjacentRegion(...args),
      cycleRegion: () => latest.current.cycleRegion(),
      setMode: (...args) => latest.current.setMode(...args),
      setSelectedSplitter: (...args) => latest.current.setSelectedSplitter(...args),
      togglePane: (...args) => latest.current.togglePane(...args),
      toggleZoom: (...args) => latest.current.toggleZoom(...args),
      expandAllPanes: () => latest.current.expandAllPanes(),
    }),
    [],
  );
  return { latest, actions };
}

export function DesktopWorkspaceProvider({
  children,
}: {
  children: React.ReactNode;
}): React.JSX.Element {
  const state = useDesktopWorkspaceFocus();
  useDesktopWorkspaceFocusSync(state);
  const { focusedPane, focusedRegion, mode, selectedSplitter, collapsedPanes } = state;
  useLayoutEffect(() => { presentUiResponse("view"); }, [focusedPane, collapsedPanes]);
  // Overlap the lazy chunk with session restoration. A cold composer still
  // owns the disabled fallback if it wins the race or the import fails.
  useEffect(() => {
    if (getVimSetting()) void preloadDesktopVimRuntime().catch((error: unknown) => globalThis.reportError(error));
  }, []);
  const { latest, actions } = useWorkspaceActions(state);
  const value = useMemo<DesktopWorkspaceContextValue>(
    () => ({ ...actions, focusedPane, focusedRegion, mode, selectedSplitter, collapsedPanes }),
    [actions, focusedPane, focusedRegion, mode, selectedSplitter, collapsedPanes],
  );
  // Legacy App props still accept the complete workspace interface. Only
  // splitter and collapse changes need to invalidate those layout consumers.
  const layout = useMemo<DesktopWorkspaceContextValue>(
    () => ({
      ...actions,
      selectedSplitter,
      collapsedPanes,
      get focusedPane() {
        return latest.current.focusedPane;
      },
      get focusedRegion() {
        return latest.current.focusedRegion;
      },
      get mode() {
        return latest.current.mode;
      },
    }),
    [actions, selectedSplitter, collapsedPanes],
  );
  return (
    <DesktopWorkspaceActionsContext.Provider value={actions}>
      <DesktopWorkspaceLayoutContext.Provider value={layout}>
        <DesktopWorkspaceContext.Provider value={value}>
          {children}
        </DesktopWorkspaceContext.Provider>
      </DesktopWorkspaceLayoutContext.Provider>
    </DesktopWorkspaceActionsContext.Provider>
  );
}

type DesktopWorkspaceActions = Omit<
  DesktopWorkspaceContextValue,
  "focusedPane" | "focusedRegion" | "mode" | "selectedSplitter" | "collapsedPanes"
>;
const DesktopWorkspaceActionsContext = createContext<DesktopWorkspaceActions | null>(null);
const DesktopWorkspaceLayoutContext = createContext<DesktopWorkspaceContextValue | null>(null);

export function useOptionalDesktopWorkspaceLayout(): DesktopWorkspaceContextValue | null {
  return useContext(DesktopWorkspaceLayoutContext);
}

export function useOptionalDesktopWorkspaceActions(): DesktopWorkspaceActions | null {
  return useContext(DesktopWorkspaceActionsContext);
}

export function useDesktopWorkspaceActions(): DesktopWorkspaceActions {
  const actions = useOptionalDesktopWorkspaceActions();
  if (!actions)
    throw new Error("useDesktopWorkspaceActions must be used inside DesktopWorkspaceProvider");
  return actions;
}

export function useDesktopWorkspace(): DesktopWorkspaceContextValue {
  const value = useContext(DesktopWorkspaceContext);
  if (!value) throw new Error("useDesktopWorkspace must be used inside DesktopWorkspaceProvider");
  return value;
}

export function useOptionalDesktopWorkspace(): DesktopWorkspaceContextValue | null {
  return useContext(DesktopWorkspaceContext);
}

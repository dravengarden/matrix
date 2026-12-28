import { useWorkerUsage } from "../service/useServiceSettings";
import { sidebarPeekHintsSnapshot, subscribeSidebarPeekHints } from "../sessions/sidebarPeekHints";
import { useInlineRenameMode } from "../rename/renameMode";
import {
  TRANSCRIPT_VIM_MODE_LABEL,
  type TranscriptVimStatus,
  useTranscriptVimStatus,
} from "./reader/transcriptVimSelectStore";
import { useDesktopCountPrefix } from "./commands/desktopCountBuffer";
import { SPATIAL_HINT_LAYER_ID } from "./commands/spatialHintJump";
import { useDesktopShellChromeController } from "./useDesktopShellChromeController";
import {
  DesktopStatusLineView,
  type StatusLineHint,
  type StatusLineStageReading,
} from "./DesktopStatusLineView";
import { useExploreSessionState } from "../explore/exploreStore";
import type { Status } from "../protocol";
import { memo, useEffect, useState, useSyncExternalStore } from "react";
import {
  retrySyncNow,
  useDesktopSessionsLoaded,
  useDesktopStatusHasSessionItems,
  useHeldDeliveries,
  useSyncStatus,
} from "./useDesktopStoreControllers";
import {
  type HeldSession,
  syncStatusDetail,
  syncStatusLabel,
  type SyncStatus,
  withHeld,
} from "../syncStatus";
import { shellSyncTone } from "./shell/resilienceModel";
import { HeldMessagesStatus } from "./HeldMessagesPopover";
import { useVimMode } from "../vimModeStore";
import { useVimSetting } from "../vimSetting";
// The single status-line / toolbar prompt-buffer status updates live.
import { type DesktopPromptStatus, useDesktopPromptStatus } from "./promptBuffer";
import { useDesktopWorkspace } from "./DesktopWorkspaceController";
import { useDesktopCommandActions } from "./commands/DesktopCommandProvider";
import type { ShortcutAvailability } from "./commands/shortcutAvailability";
import { useImeStatus } from "./vim/imeStatusStore";
import { useVimMacroRecording } from "./vim/macroStatusStore";
import { type DesktopWorkView, useDesktopWorkViewState } from "./review/desktopWorkView";
import {
  DESKTOP_LEADER_GROUPS,
  DESKTOP_RESIZE_HINT,
  DESKTOP_SHORTCUTS,
  desktopLeaderLabel,
} from "./commands/workspaceShortcuts";
import { type DesktopLeaderLayer, useDesktopLeaderOptional } from "./commands/leaderContext";
import { type LeaderSpotlightState, useLeaderSpotlight } from "../ui/primitives/LeaderSpotlight";
import {
  DESKTOP_LEADER_FOCUS_ID,
  type DesktopFocusLayerEntry,
  useTopDesktopFocusLayer,
} from "./desktopLayerFocusStore";

export interface RegionHint {
  keys: string;
  label: string;
  availability?: ShortcutAvailability;
  priority?: "high";
  claimHint?: boolean;
}

// Single-Home Shortcut Hint contract (docs/design-system-spec.md §3.2):
// Only pure keyboard motions and verbs with no visible button keycap belong in
// the Status Bar. Controls that already display their own keycaps (`V` Explore,
// `F` Stay/Follow, `G` Latest, `Mod+Enter` Send, `Mod+S` Draft, `Alt+Enter`
// Delivery, `␣UE` Rich/Raw Source, `Mod+.` Stop, `␣A` Answer, pane tabs) are
// intentionally excluded.
const HISTORY_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Scroll" },
  { keys: "Ctrl+D/U", label: "Half page" },
  { keys: "Ctrl+F/B", label: "Page" },
  { keys: "GG/G", label: "Oldest/latest" },
  { keys: "Tab", label: "Widget" },
  { keys: "H/L", label: "Close/open" },
];

const EXPLORE_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Page" },
  { keys: "Ctrl+D/U", label: "Half page" },
  { keys: "Ctrl+F/B", label: "Scroll page" },
  { keys: "GG/G", label: "Oldest/latest" },
  { keys: "P", label: "Pages" },
  { keys: "N", label: "New page" },
  { keys: "Tab", label: "Widget" },
  { keys: "H/L", label: "Close/open" },
];

const REVIEW_NAVIGATOR_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Row" },
  { keys: "L/Enter", label: "Open" },
  { keys: "H", label: "Collapse/up" },
  { keys: "[/]", label: "Tab" },
  { keys: "/", label: "Filter" },
  { keys: "'", label: "Labels" },
  { keys: DESKTOP_SHORTCUTS.reviewMark, label: "Mark" },
  { keys: DESKTOP_SHORTCUTS.reviewContext, label: "Context" },
];

const TASKS_ROSTER_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Task" },
  { keys: "Enter", label: "Open" },
  { keys: "[/]", label: "Worker" },
  { keys: "I", label: "Info" },
  { keys: "S", label: "Quote" },
];

const TASKS_READER_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Scroll" },
  { keys: "[/]", label: "Worker" },
  { keys: "T", label: "Transcript" },
  { keys: "I", label: "Info" },
  { keys: "S", label: "Quote" },
  { keys: "O", label: "Session" },
  { keys: "Shift+L", label: "Locate" },
  { keys: "X", label: "Stop" },
];

const REVIEW_DOCUMENT_HINTS: RegionHint[] = [
  { keys: "]c/[c", label: "Hunk" },
  { keys: "]f/[f", label: "File" },
  { keys: "]u", label: "Unreviewed" },
  { keys: "]d", label: "Problem" },
  { keys: "gO", label: "Outline" },
  { keys: "K", label: "Hover" },
  { keys: "gd/gr", label: "Definition/refs" },
  { keys: "gt/gT", label: "Tab" },
  { keys: "V", label: "Select" },
  { keys: "Enter", label: "Send" },
  { keys: DESKTOP_SHORTCUTS.reviewMark, label: "Mark" },
  { keys: DESKTOP_SHORTCUTS.reviewChanges, label: "Changes" },
];

const SESSIONS_LIST_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Row" },
  { keys: "GG/G", label: "First/last" },
  { keys: "'", label: "Labels" },
  { keys: "L/Enter", label: "Open" },
  { keys: "H", label: "Collapse/up" },
  { keys: "Ctrl+D/U", label: "Page" },
  { keys: "zz/zt/zb", label: "View" },
  { keys: "za/zM/zR", label: "Fold" },
  { keys: "A", label: "New session here" },
  { keys: "S", label: "Actions" },
  { keys: ",", label: "Settings" },
  { keys: "R", label: "Rename" },
  { keys: "M", label: "Move to" },
  { keys: "X", label: "Trash" },
  { keys: "N", label: "New folder" },
  { keys: "O", label: "Order mode" },
];

/** Item verbs move to the card footer only while that exact row owns the
 * visible controls. The remaining motions and unhosted verbs stay here. */
function sidebarRegionHints(projection: string): RegionHint[] {
  const [available = "", owned = ""] = projection.split("|");
  const hosted = new Set(owned.split(" "));
  const hints = SESSIONS_LIST_HINTS.filter((hint) => !hosted.has(hint.keys)).map((hint) =>
    hint.keys === "za/zM/zR" && hosted.has("za") ? { ...hint, keys: "zM/zR" } : hint,
  );
  if (available.split(" ").includes("F") && !hosted.has("F"))
    hints.push({ keys: "F", label: "Replace/fork" });
  return hints;
}

const APPROVAL_HINTS: RegionHint[] = [
  { keys: "J/K", label: "Move" },
  { keys: "1–9", label: "Pick" },
  { keys: "I", label: "Edit" },
  { keys: "Esc", label: "Back" },
];

export function desktopStatusLineRegionHints(
  region: string | null,
  projection: "history" | "explore",
  vim: boolean,
  promptStatus: DesktopPromptStatus,
  documentMode: boolean,
  sidebarHints = "",
): RegionHint[] {
  switch (region) {
    case "topbar.controls":
      return [
        { keys: "H/L", label: "Select" },
        { keys: "Enter", label: "Open" },
      ];
    case "sessions.rail":
      return [
        { keys: "J/K", label: "Folder" },
        { keys: "'", label: "Labels" },
        { keys: "L/Enter", label: "Open" },
      ];
    case "sessions.list":
      return sidebarRegionHints(sidebarHints);
    case "prompt.plan":
      return [
        { keys: "J/K", label: "Step" },
        { keys: "GG/G", label: "First/last" },
        { keys: "Enter", label: "Toggle" },
      ];
    case "prompt.queued":
      return [
        { keys: "J/K", label: "Message" },
        { keys: "I", label: "Edit" },
        { keys: "L/Enter", label: "Normal" },
        { keys: "Mod+Enter", label: "Deliver" },
        { keys: "R", label: "Cancel & keep" },
        { keys: "X", label: "Remove" },
        { keys: "O", label: "Order" },
        { keys: "Esc/H", label: "Canvas" },
      ];
    case "prompt.draft":
      return [
        { keys: "J/K", label: "Message" },
        { keys: "I", label: "Edit" },
        { keys: "L/Enter", label: "Normal" },
        { keys: "Mod+Enter", label: "Load copy" },
        { keys: "X", label: "Remove" },
        { keys: "O", label: "Order" },
        { keys: "Esc/H", label: "Canvas" },
      ];
    case "conversation.approval":
      return APPROVAL_HINTS;
    case "conversation.transcript":
      return projection === "explore" ? EXPLORE_HINTS : HISTORY_HINTS;
    case "review.navigator":
      return REVIEW_NAVIGATOR_HINTS;
    case "review.document":
      return REVIEW_DOCUMENT_HINTS;
    case "tasks.roster":
      return TASKS_ROSTER_HINTS;
    case "tasks.reader":
      return TASKS_READER_HINTS;
    case "prompt.composer": {
      if (documentMode) {
        return vim ? [{ keys: "Esc", label: "Normal" }] : [];
      }
      if (promptStatus.kind === "queued") {
        return [
          { keys: "Esc", label: promptStatus.dirty && vim ? "Normal" : "Close" },
          ...(vim
            ? [
                { keys: "[q/]q", label: "Queue" },
                { keys: "ZQ", label: "Discard" },
              ]
            : []),
        ];
      }
      if (promptStatus.kind === "scheduled") {
        return [
          { keys: "Esc", label: promptStatus.dirty && vim ? "Normal" : "Close" },
          ...(vim ? [{ keys: "ZQ", label: "Discard" }] : []),
        ];
      }
      if (promptStatus.kind === "draft") {
        return [{ keys: "Esc", label: "Save & back" }];
      }
      // Only Vim turns Esc into a mode change; Send, Delivery and Source
      // all display keycaps directly on their Prompt controls.
      return vim ? [{ keys: "Esc", label: "Normal" }] : [];
    }
    default:
      return [];
  }
}

const LEADER_HINTS: readonly RegionHint[] = [
  { keys: "Backspace", label: "Back" },
  { keys: "Esc", label: "Close" },
];
const POPUP_HINTS: readonly RegionHint[] = [
  { keys: "j/k", label: "Move" },
  { keys: "↵", label: "Select" },
  { keys: "Esc", label: "Close" },
];
const MODAL_HINTS: readonly RegionHint[] = [
  { keys: "j/k", label: "Move" },
  { keys: "⌃H/⌃L", label: "Pane" },
  { keys: "Esc", label: "Close" },
];

function layerHints(layer: DesktopFocusLayerEntry): RegionHint[] {
  return [
    ...(layer.hints ??
      (layer.kind === "leader"
        ? LEADER_HINTS
        : layer.kind === "popup"
          ? POPUP_HINTS
          : MODAL_HINTS)),
  ];
}

/** Presentation is derived from the top entry only; a lower modal's
 * focused pane or text mode must never leak into a popup's status. */
export function desktopStatusLineLayerReading(
  top: DesktopFocusLayerEntry | undefined,
  spotlight: Pick<LeaderSpotlightState, "armed" | "typed">,
  leaderLayer?: DesktopLeaderLayer,
) {
  const layer =
    top ??
    (spotlight.armed
      ? { id: DESKTOP_LEADER_FOCUS_ID, kind: "leader" as const, label: "␣" }
      : undefined);
  if (!layer) return undefined;
  if (layer.id === SPATIAL_HINT_LAYER_ID) {
    return {
      layer,
      modeLabel: "HINT",
      modeTooltip: "Spatial hint jump — type a visible label; Esc cancels",
      paneLabel: "SPATIAL",
      regionSegment: null,
      regionTooltip: "Visible controls, nearest first",
    };
  }
  const kind = layer.kind.toUpperCase();
  if (layer.id === DESKTOP_LEADER_FOCUS_ID && layer.label === "Move pick") {
    return {
      layer,
      modeLabel: "MOVE",
      modeTooltip: "File into a folder",
      paneLabel: "SESSIONS",
      regionSegment: null,
      regionTooltip: "Move pick",
    };
  }
  if (layer.kind === "leader") {
    const group = leaderLayer?.startsWith("group:")
      ? leaderLayer.slice(6)
      : spotlight.typed.toLowerCase();
    const title =
      leaderLayer === "modal"
        ? "This dialog"
        : leaderLayer === "move"
          ? "Move pick"
          : leaderLayer === "sessions"
            ? "Switch session"
            : DESKTOP_LEADER_GROUPS[group];
    return {
      layer,
      modeLabel: kind,
      modeTooltip: "Desktop leader",
      paneLabel: group === "␣" ? "␣␣" : desktopLeaderLabel(group),
      regionSegment: title?.toUpperCase() ?? layer.subLabel?.toUpperCase() ?? null,
      regionTooltip: "Leader commands",
    };
  }
  return {
    layer,
    modeLabel: kind,
    modeTooltip: `${kind}: ${layer.label}`,
    paneLabel: layer.label.toUpperCase(),
    regionSegment: [layer.subLabel, layer.mode].filter(Boolean).join(" · ").toUpperCase() || null,
    regionTooltip: "Focused overlay region and mode",
  };
}

export function transcriptVimHints(status: TranscriptVimStatus): RegionHint[] {
  if (status.searching)
    return [
      { keys: "Enter", label: "Find" },
      { keys: "Esc", label: "Cancel search", claimHint: true },
    ];
  const caret = status.mode === "caret";
  if (status.pending)
    return [
      {
        keys: status.pending,
        label:
          status.pending === "g"
            ? "Then g"
            : /^[ia]$/.test(status.pending)
              ? "Text object"
              : "Type character",
      },
      { keys: "Esc", label: "Cancel prefix", claimHint: true },
    ];
  return [
    // On a narrow status bar the terminal verb and unwind must remain
    // discoverable before the longer motion inventory yields its width.
    ...(caret
      ? [
          { keys: "v/V", label: "Select" },
          { keys: "y", label: "Yank line" },
        ]
      : [{ keys: "y/Enter", label: "Yank" }]),
    { keys: "Esc", label: caret ? "Exit caret" : "Caret", claimHint: true },
    ...(!caret
      ? [
          { keys: "o", label: "Other end" },
          { keys: "v/V", label: "Select" },
        ]
      : []),
    { keys: "h/j/k/l", label: "Move" },
    { keys: "w/b/e", label: "Word" },
    { keys: "/", label: "Find" },
    { keys: "Ctrl+H/J/K/L", label: "Window" },
  ];
}

export function desktopStatusLineHints(options: {
  focusedRegion: string | null;
  projection: "history" | "explore";
  vimEnabled: boolean;
  promptStatus: DesktopPromptStatus;
  documentMode: boolean;
  hasSessionItems: boolean;
  reorderable: boolean;
  resizingLayout: boolean;
  workspaceCommandMode: boolean;
  topLayer?: DesktopFocusLayerEntry | undefined;
  transcriptVim?: TranscriptVimStatus | null;
  backgroundActions?: number;
  sidebarHints?: string | undefined;
}): RegionHint[] {
  if (options.topLayer) return layerHints(options.topLayer);
  if (options.resizingLayout) {
    return [
      { keys: "H/L", label: "Resize" },
      { keys: "Shift+H/L", label: "Large step" },
      { keys: "Tab", label: "Next bar" },
      { keys: "Esc/Enter", label: "Done" },
    ];
  }
  if (options.workspaceCommandMode) {
    // The which-key panel lists every armed key; the status line only says how
    // to leave the layer.
    return [
      { keys: "Backspace", label: "Back", availability: "available" },
      { keys: "Esc", label: "Cancel", availability: "available" },
    ];
  }
  if (options.focusedRegion === "prompt.background") {
    const actions = options.backgroundActions ?? 0;
    return [
      { keys: "H/L", label: "Move" },
      { keys: "J/K", label: "Line" },
      ...(actions & 1 ? [{ keys: "X", label: "Stop" }] : []),
      ...(actions & 2 ? [{ keys: "Shift+L", label: "Locate" }] : []),
      ...(actions & 4 ? [{ keys: "Shift+A", label: "Ack all" }] : []),
      { keys: "Esc", label: "Prompt" },
    ];
  }
  if (options.focusedRegion === "conversation.transcript" && options.transcriptVim)
    return transcriptVimHints(options.transcriptVim);
  return [
    ...desktopStatusLineRegionHints(
      options.focusedRegion,
      options.projection,
      options.vimEnabled,
      options.promptStatus,
      options.documentMode,
      options.sidebarHints,
    ),
    // Window motion works from every region and has no host button.
    ...(options.focusedRegion ? [{ keys: "Ctrl+H/J/K/L", label: "Window" }] : []),
    ...((options.focusedRegion === "sessions.list" || options.focusedRegion === "sessions.rail") &&
    options.hasSessionItems
      ? [{ keys: DESKTOP_SHORTCUTS.switchSession, label: "Switch" }]
      : []),
    ...(options.reorderable ? [{ keys: "Shift+J/K", label: "Reorder" }] : []),
    // Splitters are 1px drag hairlines and cannot host a permanent keycap.
    { keys: DESKTOP_RESIZE_HINT, label: "Resize" },
  ];
}

function backgroundActionSnapshot(): number {
  const chip = document.activeElement?.closest<HTMLElement>("[data-background-line-chip]");
  if (!chip) return 0;
  return (chip.dataset.lineStop ? 1 : 0) | (chip.dataset.lineLocate ? 2 : 0) |
    (chip.closest("[data-background-line]")?.hasAttribute("data-line-ack-all") ? 4 : 0);
}
function subscribeBackgroundActions(listener: () => void) {
  document.addEventListener("focusin", listener);
  document.addEventListener("focusout", listener);
  return () => {
    document.removeEventListener("focusin", listener);
    document.removeEventListener("focusout", listener);
  };
}

function statusPaneLabel(
  resizing: boolean,
  region: string | null,
  pane: string,
  workView: DesktopWorkView,
  documentMode: boolean,
): string {
  if (resizing) return "layout";
  if (region === "topbar.controls") return "topbar";
  if (documentMode && pane === "prompt") return "draft";
  // The work pane names the view it shows.
  return pane === "conversation" && workView !== "conversation" ? workView : pane;
}

function promptBufferBadge(
  promptStatus: DesktopPromptStatus,
): { label: string; color: string; tooltip: string } | null {
  const pos = promptStatus.index !== undefined ? ` #${String(promptStatus.index + 1)}` : "";
  if (promptStatus.kind === "queued") {
    return promptStatus.holdStatus === "unconfirmed"
      ? {
          label: `QUEUE${pos} · HOLD UNCONFIRMED`,
          color: "warning.main",
          tooltip:
            "Editing queued message offline — server drain hold will be re-confirmed on reconnect",
        }
      : {
          label: `QUEUE${pos}`,
          color: "warning.main",
          tooltip: "Editing queued message in Prompt canvas (auto-drain held)",
        };
  }
  if (promptStatus.kind === "scheduled") {
    return {
      label: promptStatus.scheduleLabel ? `SCHEDULED · ${promptStatus.scheduleLabel}` : "SCHEDULED",
      color: "var(--cb-accent-fg)",
      tooltip: "Editing scheduled draft in Prompt canvas",
    };
  }
  if (promptStatus.kind === "draft") {
    return {
      label: `DRAFT${pos}`,
      color: "primary.main",
      tooltip: "Editing session draft in Prompt canvas",
    };
  }
  return null;
}

export function statusImeBadge(ime: ReturnType<typeof useImeStatus>) {
  return ime.phase === "composing" && ime.autoInserted
    ? {
        label: "IME → INSERT",
        color: "var(--cb-accent-fg)",
        tooltip: "Matrix detected native composition and safely entered Vim Insert mode",
      }
    : null;
}

export function statusLineSyncReading(
  rawSync: SyncStatus,
  held: readonly HeldSession[],
  sessionId: string | undefined,
  now: number,
) {
  // Held rows of this pane's session already show their failure in place;
  // only other sessions belong in the independent attention popup.
  const heldSessions = held.filter((session) => session.id !== sessionId && session.ids.length > 0);
  const sync = withHeld(rawSync, 0);
  return {
    heldSessions,
    syncLabel: syncStatusLabel(sync, now) ?? "LIVE",
    syncPhase: sync.phase,
    syncColor: `${shellSyncTone(sync.phase)}.main`,
    syncTooltip: syncStatusDetail(sync, now),
    syncLive: sync.phase === "live",
    fenced: sync.phase === "fenced",
  };
}

function useStatusLineSync(sessionId: string | undefined) {
  const rawSync = useSyncStatus();
  const held = useHeldDeliveries();
  const [, tick] = useState(0);
  const syncLive = rawSync.phase === "live";
  useEffect(() => {
    if (syncLive) return undefined;
    const timer = globalThis.setInterval(() => tick((value) => value + 1), 1000);
    return () => globalThis.clearInterval(timer);
  }, [syncLive]);
  const { heldSessions, ...reading } = statusLineSyncReading(
    rawSync,
    held.sessions,
    sessionId,
    Date.now(),
  );
  return {
    ...reading,
    onRetrySync: syncLive || reading.fenced ? undefined : retrySyncNow,
    onReload: () => globalThis.location.reload(),
    heldMessages:
      heldSessions.length > 0 ? <HeldMessagesStatus sessions={heldSessions} /> : undefined,
  };
}
function statusLineMode(
  workspace: ReturnType<typeof useDesktopWorkspace>,
  vimEnabled: boolean,
  vimMode: ReturnType<typeof useVimMode>,
) {
  const { focusedRegion, mode } = workspace;
  const activeElement = document.activeElement instanceof Element ? document.activeElement : null;
  const promptEditorContext =
    focusedRegion === "prompt.composer" ||
    (focusedRegion?.startsWith("prompt.") === true &&
      Boolean(activeElement?.closest(".cm-editor, [data-vim-command-sink]")));
  const resizingLayout = workspace.selectedSplitter !== null;
  const workspaceCommandMode = mode === "command";
  const effectiveMode = resizingLayout
    ? "resize"
    : workspaceCommandMode
      ? "command"
      : promptEditorContext && vimEnabled
        ? vimMode
        : mode;
  return { promptEditorContext, resizingLayout, workspaceCommandMode, effectiveMode };
}
export const DesktopStatusLine = memo(function DesktopStatusLine({
  sessionId,
  documentMode = false,
  stageReading,
}: {
  sessionId?: string | undefined;
  status?: Status | undefined;
  documentMode?: boolean | undefined;
  stageReading?: StatusLineStageReading | undefined;
}): React.JSX.Element {
  const countPrefix = useDesktopCountPrefix();
  const backgroundActions = useSyncExternalStore(subscribeBackgroundActions, backgroundActionSnapshot, () => 0);
  const sidebarHints = useSyncExternalStore(subscribeSidebarPeekHints, sidebarPeekHintsSnapshot, () => "");
  const readerVimStatus = useTranscriptVimStatus();
  const quotaState = useDesktopShellChromeController(sessionId);
  const workerUsage = useWorkerUsage();
  const workspace = useDesktopWorkspace();
  const commands = useDesktopCommandActions();
  const topLayer = useTopDesktopFocusLayer();
  const spotlight = useLeaderSpotlight();
  const leaderLayer = useDesktopLeaderOptional()?.layer;
  const layerReading = desktopStatusLineLayerReading(topLayer, spotlight, leaderLayer);
  const { focusedPane, focusedRegion } = workspace;
  const hasSessionItems = useDesktopStatusHasSessionItems(focusedRegion);
  const promptStatus = useDesktopPromptStatus();
  const bufferBadge = documentMode ? null : promptBufferBadge(promptStatus);
  const vimEnabled = useVimSetting();
  const vimMode = useVimMode();
  const ime = useImeStatus();
  const macro = useVimMacroRecording();
  const workView = useDesktopWorkViewState();
  const projection = useExploreSessionState(sessionId ?? "").projection;
  const syncReading = useStatusLineSync(sessionId);
  const { promptEditorContext, resizingLayout, workspaceCommandMode, effectiveMode } =
    statusLineMode(workspace, vimEnabled, vimMode);
  const renameMode = useInlineRenameMode();
  const inlineRename = renameMode !== null && !layerReading && !resizingLayout && !workspaceCommandMode;
  const transcriptVim =
    focusedRegion === "conversation.transcript" &&
    !resizingLayout &&
    !workspaceCommandMode &&
    !layerReading
      ? readerVimStatus
      : null;
  const needsRegionElement = focusedRegion === "prompt.queued" || focusedRegion === "prompt.draft";
  const regionElement = needsRegionElement
    ? document.querySelector<HTMLElement>(`[data-desktop-region="${CSS.escape(focusedRegion)}"]`)
    : null;
  // Hints follow the stage readings; before those load they would slide.
  const loaded = useDesktopSessionsLoaded();
  const hints = inlineRename || !loaded ? [] : desktopStatusLineHints({
    focusedRegion,
    projection,
    vimEnabled,
    promptStatus,
    documentMode,
    hasSessionItems,
    reorderable: regionElement?.dataset.desktopReorderable === "true",
    resizingLayout,
    workspaceCommandMode,
    topLayer: layerReading?.layer,
    transcriptVim,
    backgroundActions,
    sidebarHints,
  });
  const paneLabel = statusPaneLabel(
    resizingLayout,
    focusedRegion,
    focusedPane,
    workView,
    documentMode,
  );
  const regionLabel = workspace.selectedSplitter ?? focusedRegion;

  const regionSegment =
    regionLabel &&
    regionLabel.split(".").at(-1) !== paneLabel &&
    !(stageReading && regionLabel === "prompt.composer")
      ? (regionLabel.split(".").at(-1) ?? regionLabel).toUpperCase()
      : null;
  const imeBadge = statusImeBadge(ime);
  return (
    <DesktopStatusLineView
      countPrefix={
        transcriptVim ? `${transcriptVim.count || ""}${transcriptVim.pending ?? ""}` : countPrefix
      }
      focusLayer={layerReading?.layer}
      modeLabel={
        layerReading?.modeLabel ??
        (inlineRename
          ? renameMode.toUpperCase()
          : transcriptVim
          ? TRANSCRIPT_VIM_MODE_LABEL[transcriptVim.mode]
          : effectiveMode.toUpperCase())
      }
      modeTooltip={
        layerReading?.modeTooltip ??
        (inlineRename
          ? "Rename title · Enter saves, Escape cancels"
          : transcriptVim
          ? "Read-only transcript Vim selection"
          : promptEditorContext && vimEnabled && !resizingLayout && !workspaceCommandMode
            ? `Editor Vim mode: ${vimMode}`
            : `Workspace mode: ${effectiveMode}`)
      }
      paneLabel={layerReading?.paneLabel ?? paneLabel.toUpperCase()}
      stageReading={stageReading}
      regionSegment={layerReading ? layerReading.regionSegment : inlineRename ? "RENAME" : regionSegment}
      regionTooltip={
        layerReading?.regionTooltip ?? (resizingLayout ? "Selected resize bar" : "Focused region")
      }
      bufferBadge={bufferBadge}
      imeBadge={imeBadge}
      macro={macro}
      hints={hints as readonly StatusLineHint[]}
      allHighPriority={!!layerReading || resizingLayout || workspaceCommandMode || !!transcriptVim}
      quota={workerUsage ?? quotaState.quota}
      quotaLoading={quotaState.loading}
      onOpenUsage={() => {
        commands.execute("topbar.usage", { anyScope: true });
      }}
      {...syncReading}
      onOpenCommands={(): void => {
        commands.execute("commandPalette.open");
      }}
    />
  );
});

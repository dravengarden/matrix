import { hasActivity } from "../../api/workerActivity";
import { reviewsAvailable, ReviewCalls } from "../../service/ReviewCalls";
import { AskedSessionNotice } from "../../askedSessionNotice";
import { heldReason, tabFunction } from "../../service/serviceFunctions";
import { ReaderLifecycle } from "../reader/DesktopConversationReader";
import { Box, Stack } from "@mui/material";
import {
  createContext,
  lazy,
  memo,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useContext,
  useState,
} from "react";
import { Notice, ChromeAction, Text, uiSize, useUiTokens } from "../../ui";
import { ComposerRecovery } from "../../PutBackButton";
import { DesktopConversationReader } from "../reader";
import { ApprovalOverReader } from "../reader/ApprovalOverReader";
import { useStageReaderProps } from "../reader/useStageReaderProps";
import { useDesktopAttention } from "../attention/attentionContext";
import { DesktopWorkspaceContext, useDesktopWorkspace } from "../DesktopWorkspaceController";
import { DesktopApprovalDock } from "../DesktopApprovalDock";
import { DesktopReadOnlySystemSession } from "../DesktopShellResilienceHost";
import type { SessionMeta } from "../../protocol";
import type { PaneSlot, PaneSlotId, StageSurface, TilingState } from "../stage/tilingStore";
import { activePaneSurface } from "../stage/tilingStore";
import { DesktopStageContext, useDesktopStage } from "./stageContext";
import { DesktopWorkTabStrip } from "./DesktopWorkTabStrip";
import { BranchSwitcherModal } from "../../LineageBranchSwitcher";
import { useBranchRelationCount } from "../../lineage/useLineageBranchStore";
import { useDesktopCommand } from "../commands/commandRegistryStore";
import { desktopLeaderSequence, DESKTOP_WORKSPACE_KEYS } from "../commands/workspaceShortcuts";
import { DesktopStageSplitter } from "./DesktopStageSplitter";
import { DesktopDocRefHost } from "../../pinnedDocs/DocRefHost";
import { StagePinnedDoc } from "./StagePinnedDoc";
import { StageArtifactPane, StageDraftReader } from "./StageArtifactPane";
import { StageTaskPane } from "./StageTaskPane";
import { writableSession } from "./stageModel";
import { desktopRootKey } from "../desktopTabWorkingSet";
import {
  requestPromptClear,
  requestPromptCompact,
  requestPromptStop,
  usePromptSessionActions,
} from "../prompt/usePromptSessionActions";
import { PromptSessionConfirm } from "../prompt/PromptSessionConfirm";
import { ProviderUpdateDialog } from "../../ProviderUpdateDialog";
import { sessionProviderUpdate } from "../../providerUpdateOffer";

const DesktopReviewView = lazy(async () => {
  const module = await import("../review/DesktopReviewView");
  return { default: module.DesktopReviewView };
});

export function surfaceKey(surface: StageSurface | null | undefined): string {
  if (!surface) return "";
  if (surface.kind === "pinned_doc") return `pinned_doc:${surface.itemId}`;
  const session = surface.sessionId ?? "";
  return surface.kind === "session"
    ? `session:${session}`
    : `${surface.kind}:${session.length}:${session}:${surface.itemId}`;
}

const TabActionsContext = createContext<ReturnType<typeof useDesktopStage>["tabActions"] | null>(
  null,
);

function useTabActions() {
  const actions = useContext(TabActionsContext);
  if (!actions) throw new Error("Missing stage tab actions");
  return actions;
}

const StageReader = memo(function StageReader({
  session,
  paneId,
  onOpenBranches,
}: {
  session: SessionMeta;
  paneId: PaneSlotId;
  onOpenBranches: (sessionId: string) => void;
}) {
  const props = useStageReaderProps(session);
  const { showTab } = useTabActions();
  const writable = writableSession(session);
  const relationCount = useBranchRelationCount(session.id);
  const openBranches = useCallback(() => onOpenBranches(session.id), [onOpenBranches, session.id]);
  const onOpenMessageDocument = useCallback(
    (id: string) =>
      showTab(paneId, {
        // Keep the persisted tab identity; only the presentation name changes.
        id: `reply:${id}`,
        surface: { kind: "doc", sessionId: session.id, itemId: `message:${id}` },
      }),
    [paneId, session.id, showTab],
  );
  return (
    <DesktopDocRefHost sessionId={session.id}>
      <StageReaderLifecycle session={session} paneId={paneId}>
        <DesktopConversationReader
          {...props}
          paneId={paneId}
          onOpenMessageDocument={onOpenMessageDocument}
          onOpenBranches={writable || relationCount > 0 ? openBranches : undefined}
        />
      </StageReaderLifecycle>
    </DesktopDocRefHost>
  );
});

function StageReaderLifecycle({
  session,
  paneId,
  children,
}: {
  session: SessionMeta;
  paneId: PaneSlotId;
  children: React.ReactNode;
}) {
  const stage = useDesktopStage();
  const workspace = useDesktopWorkspace();
  const writable = writableSession(session);
  const providerUpdate = sessionProviderUpdate(session);
  const [providerUpdateOpen, setProviderUpdateOpen] = useState(false);
  useEffect(() => {
    setProviderUpdateOpen(false);
  }, [session.id, providerUpdate?.digest]);
  // The bound Prompt stays mounted even when folded. Its hook owns the
  // confirmation events and chords; a reader only owns its own dialog
  // when it is showing a different writable session.
  const promptOwns = stage.hasPrompt && session.id === stage.prompt.bound?.sessionId;
  const { actions, confirmation } = usePromptSessionActions(session.id, session.status, {
    registerCommands: false,
  });
  const close = confirmation.close;
  useEffect(() => {
    if (promptOwns || !writable) close();
  }, [promptOwns, writable, close]);
  const readerOwnsKeys = workspace.focusedRegion === "conversation.transcript";
  // The legacy reader controller reads only pane ownership, transcript
  // scope and Vim eligibility. Keep the full dock and document route owners
  // outside these snapshots so they always see the current binding and layout.
  const focused = stage.state.focusedPaneId === paneId;
  const inScope = focused && readerOwnsKeys;
  const vimEligible = inScope && workspace.mode === "normal" && workspace.selectedSplitter === null;
  const readerStage = useMemo(() => stage, [stage.tiling, focused]);
  const readerWorkspace = useMemo(
    () => (focused ? workspace : { ...workspace, focusedRegion: null }),
    [focused, inScope, vimEligible],
  );
  const lifecycleInScope =
    stage.hasPrompt && stage.prompt.bound !== null && (readerOwnsKeys ? focused : promptOwns);
  const lifecycle = writable
    ? {
        stop: {
          busy: actions.stop.busy,
          inScope: lifecycleInScope,
          open: promptOwns ? () => requestPromptStop(session.id) : actions.stop.open,
        },
        ...(actions.compact && {
          compact: {
            ...actions.compact,
            inScope:
              lifecycleInScope && (readerOwnsKeys || workspace.focusedRegion === "prompt.composer"),
            open: promptOwns ? () => requestPromptCompact(session.id) : actions.compact.open,
          },
        }),
        ...(actions.clear && {
          clear: {
            inScope:
              lifecycleInScope && (readerOwnsKeys || workspace.focusedRegion === "prompt.composer"),
            open: promptOwns ? () => requestPromptClear(session.id) : actions.clear.open,
          },
        }),
        reload: {
          inScope: focused,
          open: () => stage.reloadPane(paneId),
        },
        ...(providerUpdate && {
          providerUpdate: {
            version: providerUpdate.version,
            scheduled: Boolean(providerUpdate.when_idle),
            inScope: true,
            open: () => setProviderUpdateOpen(true),
          },
        }),
      }
    : undefined;
  return (
    <ComposerRecovery.Provider value={!session.system}>
      <ReaderLifecycle.Provider value={lifecycle}>
        <DesktopStageContext.Provider value={readerStage}>
          <DesktopWorkspaceContext.Provider value={readerWorkspace}>
            {children}
          </DesktopWorkspaceContext.Provider>
        </DesktopStageContext.Provider>
      </ReaderLifecycle.Provider>
      {writable && !promptOwns && <PromptSessionConfirm key={confirmation.sessionId} data={confirmation} />}
      {writable && providerUpdateOpen && providerUpdate && (
        <ProviderUpdateDialog session={session} onClose={() => setProviderUpdateOpen(false)} />
      )}
    </ComposerRecovery.Provider>
  );
}

function SessionTile({
  session,
  paneId,
  onOpenBranches,
}: {
  session: SessionMeta;
  paneId: PaneSlotId;
  onOpenBranches: (sessionId: string) => void;
}) {
  return (
    <>
      {session.system && <DesktopReadOnlySystemSession />}
      <ApprovalOverReader
        request={<DesktopApprovalDock sessionId={session.id} paneId={paneId} />}
      >
        {session.provider === "" ? (
          <AskedSessionNotice sessionId={session.id} />
        ) : (
          <StageReader session={session} paneId={paneId} onOpenBranches={onOpenBranches} />
        )}
      </ApprovalOverReader>
    </>
  );
}

function PaneBody({
  pane,
  onOpenBranches,
}: {
  pane: PaneSlot;
  onOpenBranches: (sessionId: string) => void;
}) {
  const stage = useDesktopStage();
  const surface = activePaneSurface(pane);
  const session = surface?.sessionId ? stage.sessions.get(surface.sessionId) : undefined;
  if (session && surface?.kind === "review" && surface.itemId === "reviews" && reviewsAvailable(session.id)) {
    return <ReviewCalls key={session.id} session={session.id} />;
  }
  if (session && surface?.kind === "tasks" && hasActivity(session.id)) {
    return <StageTaskPane parent={session.id} taskKey={surface.itemId} paneId={pane.id} />;
  }
  if (session && surface && surface.kind !== "session" && heldReason(tabFunction(surface), session.id, session) && !(surface?.kind === "pinned_doc" && surface.itemId.startsWith("n-pin-") && !heldReason("message.pin",session.id))) {
    return <SessionTile session={session} paneId={pane.id} onOpenBranches={onOpenBranches} />;
  }
  const reviewAllowed =
    surface?.kind === "review" &&
    !!session &&
    (session.id === stage.root?.id ||
      (surface.itemId.startsWith("file:") &&
        desktopRootKey(session.id, stage.parents) === stage.root?.id));
  return (
    <TileContent
      key={surfaceKey(surface)}
      paneId={pane.id}
      surface={surface}
      session={session}
      reviewAllowed={reviewAllowed}
      pinnedTab={surface?.kind === "pinned_doc" ? pane.activeTabId : null}
      focused={surface?.kind === "pinned_doc" && stage.state.focusedPaneId === pane.id}
      onOpenBranches={onOpenBranches}
    />
  );
}

const TileContent = memo(function TileContent({
  paneId,
  surface,
  session,
  reviewAllowed,
  pinnedTab,
  focused,
  onOpenBranches,
}: {
  paneId: PaneSlotId;
  surface: StageSurface | null;
  session: SessionMeta | undefined;
  reviewAllowed: boolean;
  pinnedTab: string | null;
  focused: boolean;
  onOpenBranches: (sessionId: string) => void;
}) {
  const actions = useTabActions();
  if (!surface)
    return (
      <Stack
        data-desktop-region="cockpit.empty-pane"
        data-desktop-focus-default
        tabIndex={-1}
        alignItems="center"
        justifyContent="center"
        gap={uiSize(8)}
        sx={{ flex: 1, minHeight: 0 }}
      >
        <Text tone="muted">Choose a session, agent or document.</Text>
        <ChromeAction
          icon={<Box component="span">+</Box>}
          shortcut="␣WN"
          label="New work tab"
          onClick={() => actions.setNewTabPane(paneId)}
        />
      </Stack>
    );
  if (surface.kind === "pinned_doc")
    return (
      <StagePinnedDoc
        id={surface.itemId}
        focused={focused}
        {...(surface.readingMode ? { mode: surface.readingMode } : {})}
        {...(surface.readingRequest !== undefined
          ? { readingRequest: surface.readingRequest }
          : {})}
        close={() => actions.closeTab(paneId, pinnedTab!)}
      />
    );
  if (surface.kind === "draft") return <StageDraftReader id={surface.itemId} paneId={paneId} />;
  if (!session) return <Notice tone="warning">This session is no longer available.</Notice>;
  switch (surface.kind) {
    case "session":
      return <SessionTile session={session} paneId={paneId} onOpenBranches={onOpenBranches} />;
    case "review": {
      const source = surface.itemId.startsWith("file:");
      // Ordinary Review is ambient to Main. A file ref has an explicit
      // origin and may read an attached child's worktree in the root layout.
      // Never substitute Main's checkout for a child's ref.
      return reviewAllowed ? (
        <Suspense fallback={null}>
          <DesktopReviewView
            active
            {...(source
              ? {
                  sourceRef: {
                    sessionId: session.id,
                    path: surface.itemId.slice("file:".length),
                    ...(surface.sourceRequest !== undefined
                      ? { request: surface.sourceRequest }
                      : {}),
                    ...(surface.line !== undefined ? { line: surface.line } : {}),
                  },
                }
              : {})}
          />
        </Suspense>
      ) : (
        <Notice tone="neutral">Choose this session’s worktree in the root’s Code Review.</Notice>
      );
    }
    case "plan":
      return <StageArtifactPane sessionId={session.id} paneId={paneId} root="" plan />;
    case "artifact":
    case "doc":
      return (
        <StageArtifactPane
          sessionId={session.id}
          paneId={paneId}
          root={surface.itemId === "workspace" ? "" : surface.itemId}
          document={surface.kind === "doc"}
        />
      );
    case "tasks":
    case "call":
      return <StageTaskPane parent={session.id} taskKey={surface.itemId} paneId={paneId} />;
    default:
      return <Notice tone="neutral">This surface is not available in this session.</Notice>;
  }
});

export function gridGeometry(
  state: Pick<TilingState, "preset" | "columnRatio" | "rowRatio" | "zoomedPaneId">,
) {
  const columns = state.zoomedPaneId === null && ["1x2", "1+2", "2x2"].includes(state.preset);
  const rows = state.zoomedPaneId === null && ["2x1", "1+2", "2x2"].includes(state.preset);
  const tracks = (ratio: number) => `minmax(0, ${ratio}fr) 1px minmax(0, ${1 - ratio}fr)`;
  const areaFor = (pane: PaneSlotId): { gridColumn: string; gridRow: string } => {
    if (state.zoomedPaneId !== null || state.preset === "1")
      return { gridColumn: "1", gridRow: "1" };
    if (state.preset === "1x2") return { gridColumn: pane === 1 ? "1" : "3", gridRow: "1" };
    if (state.preset === "2x1") return { gridColumn: "1", gridRow: pane === 1 ? "1" : "3" };
    if (state.preset === "1+2")
      return {
        gridColumn: pane === 1 ? "1" : "3",
        gridRow: pane === 1 ? "1 / -1" : pane === 2 ? "1" : "3",
      };
    return { gridColumn: pane === 1 || pane === 3 ? "1" : "3", gridRow: pane <= 2 ? "1" : "3" };
  };
  return {
    columns,
    rows,
    areaFor,
    gridTemplateColumns: columns ? tracks(state.columnRatio) : "minmax(0, 1fr)",
    gridTemplateRows: rows ? tracks(state.rowRatio) : "minmax(0, 1fr)",
    rowSplitterColumn: state.preset === "1+2" ? "3" : "1 / -1",
  };
}

/** One lineage-command owner for the stage. Each reader dock opens its
 * own session's lineage;
 * the leader command follows the currently selected surface's session. */
function useStageBranches() {
  const stage = useDesktopStage();
  const [sessionId, setSessionId] = useState<string | null>(null);
  const selectedId = stage.focusedTab?.surface.sessionId;
  const selected = (selectedId ? stage.sessions.get(selectedId) : undefined) ?? stage.root;
  const target = selected && !selected.system ? selected.id : null;
  useDesktopCommand(
    useMemo(
      () => ({
        id: "session.branches",
        title: "Switch Branch or Lineage",
        description: "Jump between ancestor conversations and sibling forks",
        group: "Session",
        sequence: desktopLeaderSequence(DESKTOP_WORKSPACE_KEYS.sessionsBranches),
        surface: "session" as const,
        when: () => target !== null,
        run: () => setSessionId(target),
      }),
      [target, stage.state.chrome.topTabs],
    ),
  );
  return { sessionId, setSessionId };
}

export function DesktopTilingWorkStage() {
  const stage = useDesktopStage();
  const attention = useDesktopAttention();
  const workspace = useDesktopWorkspace();
  const branches = useStageBranches();
  const activate = (id: PaneSlotId) => {
    if (id !== stage.tiling.get().focusedPaneId) attention?.cancelAutoReturn();
    stage.focusPane(id);
  };
  const tokens = useUiTokens();
  const grid = gridGeometry(stage.state);
  return (
    <Box
      data-cockpit-grid
      data-cockpit-layout={stage.state.preset}
      data-cockpit-zoom={stage.state.zoomedPaneId ?? undefined}
      sx={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        display: "grid",
        gridTemplateColumns: grid.gridTemplateColumns,
        gridTemplateRows: grid.gridTemplateRows,
        bgcolor: tokens.surface.canvas,
      }}
    >
      <TabActionsContext.Provider value={stage.tabActions}>
        {stage.visiblePanes.map((pane) => (
          <Box
            component="section"
            key={pane.id}
            aria-label={`Work pane ${pane.id}`}
            data-desktop-pane="conversation"
            data-desktop-stage-pane={pane.id}
            data-cockpit-focused={
              stage.state.focusedPaneId === pane.id && workspace.focusedPane === "conversation"
                ? "true"
                : undefined
            }
            tabIndex={-1}
            // A pane is selected before an action or text-field click; just
            // focusing a pane is observation, not a worker-open operation.
            onPointerDownCapture={() => activate(pane.id)}
            onFocusCapture={() => activate(pane.id)}
            sx={{
              ...grid.areaFor(pane.id),
              position: "relative",
              display: "flex",
              flexDirection: "column",
              minWidth: 0,
              minHeight: 0,
              overflow: "hidden",
              containerType: "inline-size",
              outline: "none",
            }}
          >
            <DesktopWorkTabStrip pane={pane} />
            <PaneBody pane={pane} onOpenBranches={branches.setSessionId} />
          </Box>
        ))}
      </TabActionsContext.Provider>
      {grid.columns && (
        <DesktopStageSplitter id="columns" sx={{ gridColumn: "2", gridRow: "1 / -1" }} />
      )}
      {grid.rows && (
        <DesktopStageSplitter id="rows" sx={{ gridColumn: grid.rowSplitterColumn, gridRow: "2" }} />
      )}
      {branches.sessionId && (
        <BranchSwitcherModal
          key={branches.sessionId}
          sessionId={branches.sessionId}
          open
          desktop
          onClose={() => branches.setSessionId(null)}
        />
      )}
    </Box>
  );
}

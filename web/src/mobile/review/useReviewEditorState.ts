import { useCallback, useEffect, useRef, useState } from "react";
import type { CodeLanguage, GitCommitSummary } from "../../review/codeApi";
import type { GitReviewEntry } from "../../review/gitReviewModel";
import type { ReviewBufferMode } from "../../review/ownedReviewBuffer";
import type { ReviewProgress } from "../../review/reviewProgress";
import { setReviewLanguageCapabilities } from "../../review/reviewSettings";
import { useRetargetedTouchClickGuard } from "../../useReliableTouchTap";
import { heldReason } from "../../service/serviceFunctions";
import type { ReviewTarget, SymbolPoint, SymbolRestoreRequest } from "./DocumentView";
import type { ReviewTabCloseRequest } from "./ReviewBottomChrome";
import { useReviewSlotContainers } from "./reviewDocumentSlots";
import { isMarkdownReviewPath } from "./reviewMarkdown";
import type { ReviewMode } from "./reviewMode";
import type { ReviewTab } from "./reviewTabs";
import type { ReviewRepositoryContext } from "./useReviewBufferAndManifest";
import type { CodeNavigationEntry } from "./useReviewCodeNavigation";
import type { useReviewWorkspaceBinding } from "./useReviewWorkspaceBinding";

function useReviewNavigationState() {
  const [tabs, setTabs] = useState<ReviewTab[]>([]);
  const tabScrollPositions = useRef(new Map<string, unknown>());
  const readScrollPosition = useCallback(
    (key: string): unknown => tabScrollPositions.current.get(key),
    [],
  );
  const rememberScrollPosition = useCallback((key: string, top: number): void => {
    if (!Number.isFinite(top) || top < 0) return;
    tabScrollPositions.current.set(key, top);
  }, []);
  const [tabCloseRequest, setTabCloseRequest] = useState<ReviewTabCloseRequest>();
  const [gitQueue, setGitQueue] = useState<GitReviewEntry[]>([]);
  const [gitComparison, setGitComparison] = useState<string | null | undefined>(undefined);
  const [previewAnchor, setPreviewAnchor] = useState<
    { path: string; hash: string; id: number } | undefined
  >(undefined);
  const previewAnchorId = useRef(0);
  const [navigationHistory, setNavigationHistory] = useState<CodeNavigationEntry[]>([]);
  const [navigationForwardHistory, setNavigationForwardHistory] = useState<CodeNavigationEntry[]>(
    [],
  );
  const [symbolRestore, setSymbolRestore] = useState<SymbolRestoreRequest>();
  const [closeSymbolRequest, setCloseSymbolRequest] = useState(0);
  const currentSymbol = useRef<SymbolPoint | undefined>(undefined);
  const currentVisibleLine = useRef<number | undefined>(undefined);
  const currentNavigationFrame = useRef<CodeNavigationEntry | undefined>(undefined);
  const symbolRestoreId = useRef(0);
  const revealRangeId = useRef(0);
  const [outlineOpen, setOutlineOpen] = useState(false);
  const [manifestRefreshRequest, setManifestRefreshRequest] = useState(0);
  const [bufferRecoveryRequest, setBufferRecoveryRequest] = useState(0);
  const manifestRevision = useRef<string | undefined>(undefined);

  return {
    tabs,
    setTabs,
    readScrollPosition,
    rememberScrollPosition,
    tabCloseRequest,
    setTabCloseRequest,
    gitQueue,
    setGitQueue,
    gitComparison,
    setGitComparison,
    previewAnchor,
    setPreviewAnchor,
    previewAnchorId,
    navigationHistory,
    setNavigationHistory,
    navigationForwardHistory,
    setNavigationForwardHistory,
    symbolRestore,
    setSymbolRestore,
    closeSymbolRequest,
    setCloseSymbolRequest,
    currentSymbol,
    currentVisibleLine,
    currentNavigationFrame,
    symbolRestoreId,
    revealRangeId,
    outlineOpen,
    setOutlineOpen,
    manifestRefreshRequest,
    setManifestRefreshRequest,
    bufferRecoveryRequest,
    setBufferRecoveryRequest,
    manifestRevision,
  };
}

export function useReviewEditorState(
  workspaceIdentity: string | undefined,
  workspaceSessionId: string | undefined,
  activeSessionId: string | null | undefined,
) {
  const [mode, setMode] = useState<ReviewMode>("git");
  const [markdownPreview, setMarkdownPreview] = useState(true);
  const [sourceState, setSourceTarget] = useState<
    Extract<ReviewTarget, { kind: "source" }> | undefined
  >();
  const [diffState, setDiffTarget] = useState<
    Extract<ReviewTarget, { kind: "diff" }> | undefined
  >();
  const [commitState, setCommitTarget] = useState<{
    commit: GitCommitSummary;
    path?: string;
  }>();
  const documentContext = useRef(workspaceIdentity);
  const sameDocumentContext = documentContext.current === workspaceIdentity;
  const sourceTarget = sameDocumentContext ? sourceState : undefined;
  const diffTarget = sameDocumentContext ? diffState : undefined;
  const commitTarget = sameDocumentContext ? commitState : undefined;
  const [commitPaths, setCommitPaths] = useState<readonly string[]>([]);
  const target: ReviewTarget =
    mode === "files" ? (sourceTarget ?? { kind: "changes" }) : (diffTarget ?? { kind: "changes" });

  const [closeRequest, setCloseRequest] = useState(0);
  const [toggleDrawerRequest, setToggleDrawerRequest] = useState(0);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [sessionSwitcherOpen, setSessionSwitcherOpen] = useState(false);
  const [directoryEditing, setDirectoryEditing] = useState(false);
  const [contextTab, setContextTab] = useState<"sessions" | "projects">("sessions");
  const [contextProjectKey, setContextProjectKey] = useState<string>();
  const [inlineNavigationContainer, setInlineNavigationContainer] = useState<HTMLElement | null>(
    null,
  );
  const [documentSlots, slotRefs] = useReviewSlotContainers();
  const navigationTouchGuard = useRetargetedTouchClickGuard<HTMLDivElement>();
  const [contextError, setContextError] = useState<string>();
  const [sessionHistory, setSessionHistory] = useState<string[]>([]);
  const sessionListRef = useRef<HTMLDivElement>(null);
  const projectContextSessionRef = useRef(activeSessionId);
  const observedSessionRef = useRef<string | undefined>(undefined);
  const pullBindRef = useRef<AbortController | undefined>(undefined);
  const suppressedHistoryTargetRef = useRef<string | undefined>(undefined);
  const [reviewProgress, setReviewProgress] = useState<ReviewProgress>({});
  const [currentRevision, setCurrentRevision] = useState<string>();
  const [dataRevision, setDataRevision] = useState(0);
  const [changeCount, setChangeCount] = useState(0);
  const [repositoryContext, setRepositoryContext] = useState<ReviewRepositoryContext>();
  const [languageData, setLanguageData] = useState<CodeLanguage>();
  const [bufferSelection, setBufferSelection] = useState<{
    sessionId: string;
    mode: ReviewBufferMode;
  }>();
  const bufferMode =
    bufferSelection?.sessionId === workspaceSessionId ? bufferSelection?.mode : undefined;
  const navState = useReviewNavigationState();

  return {
    mode,
    setMode,
    markdownPreview,
    setMarkdownPreview,
    sourceTarget,
    setSourceTarget,
    diffTarget,
    setDiffTarget,
    commitTarget,
    setCommitTarget,
    commitPaths,
    setCommitPaths,
    documentContext,
    target,
    closeRequest,
    setCloseRequest,
    toggleDrawerRequest,
    setToggleDrawerRequest,
    drawerOpen,
    setDrawerOpen,
    sessionSwitcherOpen,
    setSessionSwitcherOpen,
    directoryEditing,
    setDirectoryEditing,
    contextTab,
    setContextTab,
    contextProjectKey,
    setContextProjectKey,
    inlineNavigationContainer,
    setInlineNavigationContainer,
    documentSlots,
    slotRefs,
    navigationTouchGuard,
    contextError,
    setContextError,
    sessionHistory,
    setSessionHistory,
    sessionListRef,
    projectContextSessionRef,
    observedSessionRef,
    pullBindRef,
    suppressedHistoryTargetRef,
    reviewProgress,
    setReviewProgress,
    currentRevision,
    setCurrentRevision,
    dataRevision,
    setDataRevision,
    changeCount,
    setChangeCount,
    repositoryContext,
    setRepositoryContext,
    languageData,
    setLanguageData,
    bufferSelection,
    setBufferSelection,
    bufferMode,
    ...navState,
  };
}

export function useReviewSyncedStateEffects(
  binding: ReturnType<typeof useReviewWorkspaceBinding>,
  state: ReturnType<typeof useReviewEditorState>,
): void {
  const syncedReviewRef = useRef(binding.syncedReview);
  syncedReviewRef.current = binding.syncedReview;
  const { workspaceIdentity, workspace, syncedReview, currentSession } = binding;
  const filesHeld = heldReason("session.files", currentSession?.id, currentSession) !== undefined;
  const changesHeld = heldReason("session.changes", currentSession?.id, currentSession) !== undefined;

  useEffect(() => {
    state.setTabCloseRequest(undefined);
    state.manifestRevision.current = undefined;
    state.setDataRevision(0);
    state.setChangeCount(0);
    state.setRepositoryContext(undefined);
    state.setGitQueue([]);
    state.setGitComparison(undefined);
    setReviewLanguageCapabilities(undefined);
    state.setBufferSelection(undefined);
    state.documentContext.current = workspaceIdentity;
    state.setSourceTarget(undefined);
    state.setNavigationHistory([]);
    state.setNavigationForwardHistory([]);
    state.setSymbolRestore(undefined);
    state.currentSymbol.current = undefined;
    state.currentVisibleLine.current = undefined;
    state.setDiffTarget(undefined);
    state.setCommitTarget(undefined);
    state.setCurrentRevision(undefined);
  }, [workspaceIdentity]);

  useEffect(() => {
    const mode = changesHeld ? "files" : filesHeld ? "git" : syncedReview.mode;
    state.setMode(mode);
    if (mode === "files") state.setCommitTarget(undefined);
  }, [changesHeld, filesHeld, syncedReview.mode, workspace?.sessionId]);

  useEffect(() => {
    state.setTabs(syncedReview.tabs.map((tab) => ({ kind: "source", ...tab })));
  }, [syncedReview.tabs, workspace?.sessionId]);

  useEffect(() => {
    state.setReviewProgress({ ...syncedReview.progress });
  }, [syncedReview.progress, workspace?.sessionId]);

  useEffect(() => {
    const path = syncedReview.active;
    if (!path) {
      state.setSourceTarget(undefined);
      return;
    }
    state.setMarkdownPreview(isMarkdownReviewPath(path));
    const line = syncedReviewRef.current.positions?.[path]?.line;
    state.setCloseRequest((value) => value + 1);
    state.setSourceTarget((current) =>
      current?.path === path
        ? current
        : {
            kind: "source",
            path,
            ...(line === undefined
              ? {}
              : {
                  revealLine: line,
                  revealRequestId: ++state.revealRangeId.current,
                }),
          },
    );
  }, [syncedReview.active, syncedReview.open_revision, workspace?.sessionId]);
}

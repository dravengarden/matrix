import { Stack } from "@mui/material";
import { useCallback } from "react";
import { useControlPlaneSessionActivity } from "../../controlPlane";
import { navigationHaptic } from "../../haptic";
import { invalidateDiffCache } from "../../review/diffCache";
import { useReviewSettings } from "../../review/reviewSettings";
import { reviewStateKey, worktreeContextId } from "../../reviewDirectoryDefault";
import { mutateReviewState } from "./reviewStateMutations";
import { RemoteReviewApp } from "./RemoteReviewApp";
import { ReviewBottomChrome } from "./ReviewBottomChrome";
import { ReviewContextSheet } from "./ReviewContextSheet";
import { ReviewDrawerShell } from "./ReviewDrawerShell";
import { commitFileTabs } from "./reviewTabs";
import { ReviewDocumentPane, ReviewDrawerContent } from "./ReviewWorkspaceBody";
import {
  describeTabCloseRequest,
  useReviewBufferLease,
  useReviewManifestSync,
  useReviewProgressState,
  useReviewSelectionActions,
} from "./useReviewBufferAndManifest";
import { useReviewCodeNavigation } from "./useReviewCodeNavigation";
import { useReviewContextActions } from "./useReviewContextActions";
import { useReviewEditorState, useReviewSyncedStateEffects } from "./useReviewEditorState";
import { useReviewWorkspaceBinding } from "./useReviewWorkspaceBinding";

export { DocumentView } from "./DocumentView";

interface ReviewAppShellProps {
  binding: ReturnType<typeof useReviewWorkspaceBinding>;
  state: ReturnType<typeof useReviewEditorState>;
  nav: ReturnType<typeof useReviewCodeNavigation>;
  ctx: ReturnType<typeof useReviewContextActions>;
  progress: ReturnType<typeof useReviewProgressState>;
  selection: ReturnType<typeof useReviewSelectionActions>;
  settings: ReturnType<typeof useReviewSettings>;
  callbacks: {
    handleDrawerOpenChange: (open: boolean) => void;
    adoptManifestRevision: (revision: string) => void;
    changeGitComparison: (comparison: string | null) => void;
    adoptGitComparison: (comparison: string | null) => void;
    requestBufferRecovery: () => void;
  };
}

function ReviewAppShellDocument({
  binding,
  state,
  nav,
  ctx,
  selection,
  requestBufferRecovery,
}: Pick<ReviewAppShellProps, "binding" | "state" | "nav" | "ctx" | "selection"> & {
  requestBufferRecovery: () => void;
}): React.JSX.Element {
  const { workspace, boundWorkspace, syncedReview } = binding;
  const { followMarkdownLink } = nav;
  const { previewAnchor } = state;
  return (
    <ReviewDocumentPane
      mode={state.mode}
      target={state.target}
      commitTarget={state.commitTarget}
      workspace={workspace}
      boundSessionId={boundWorkspace?.sessionId}
      resolvedDirectoryError={binding.resolvedDirectory.error}
      onOpenContextSwitcher={ctx.openContextSwitcher}
      onSelectCommitPath={(path) =>
        state.setCommitTarget((current) =>
          current ? { commit: current.commit, ...(path ? { path } : {}) } : current,
        )
      }
      onCommitFiles={state.setCommitPaths}
      setInlineNavigationContainer={state.setInlineNavigationContainer}
      documentSlots={state.documentSlots}
      sendSelectionToAgent={selection.sendSelectionToAgent}
      explainSelection={selection.explainSelection}
      bufferMode={state.bufferMode}
      dataRevision={state.dataRevision}
      active={binding.active}
      outlineOpen={state.outlineOpen}
      onOutlineClose={() => state.setOutlineOpen(false)}
      outlineLine={
        state.target.kind !== "changes"
          ? syncedReview.positions?.[state.target.path]?.line
          : undefined
      }
      onOutlineSelect={(line) => {
        if (state.target.kind === "changes") return;
        state.setMarkdownPreview(false);
        state.setSourceTarget({
          kind: "source",
          path: state.target.path,
          revealLine: line,
          revealRequestId: ++state.revealRangeId.current,
        });
      }}
      onRevision={state.setCurrentRevision}
      markdownPreview={state.markdownPreview}
      languageData={
        state.target.kind !== "changes" && state.languageData?.path === state.target.path
          ? state.languageData
          : undefined
      }
      symbolRestore={state.symbolRestore}
      closeSymbolRequest={state.closeSymbolRequest}
      onRestoreSymbolConsumed={(id) =>
        state.setSymbolRestore((request) => (request?.id === id ? undefined : request))
      }
      onSymbolOpenChange={(point) => {
        state.currentSymbol.current = point;
        const frame = state.currentNavigationFrame.current;
        if (state.target.kind !== "changes" && frame && frame.path === state.target.path) {
          const { symbol: _symbol, ...frameWithoutSymbol } = frame;
          state.currentNavigationFrame.current = {
            ...frameWithoutSymbol,
            ...(point ? { symbol: point } : {}),
          };
        }
      }}
      onVisibleSourceLine={(line) => {
        state.currentVisibleLine.current = line;
        const frame = state.currentNavigationFrame.current;
        if (state.target.kind !== "changes" && frame && frame.path === state.target.path) {
          state.currentNavigationFrame.current = { ...frame, revealLine: line };
        }
      }}
      onBufferUnavailable={requestBufferRecovery}
      readScrollPosition={state.readScrollPosition}
      rememberScrollPosition={state.rememberScrollPosition}
      onMarkdownLink={followMarkdownLink}
      previewAnchor={previewAnchor}
      onNavigateCode={nav.handleNavigateCode}
    />
  );
}

function ReviewAppShellChrome({
  binding,
  state,
  nav,
  ctx,
  progress,
  settings,
  navigationInline,
}: Pick<ReviewAppShellProps, "binding" | "state" | "nav" | "ctx" | "progress" | "settings"> & {
  navigationInline: boolean;
}): React.JSX.Element {
  const { workspace, projectCodeContext, syncedReview } = binding;
  const { commitPaths } = state;
  const { tabCloseTitle, tabCloseDetail, tabCloseAction } = describeTabCloseRequest(
    state.tabCloseRequest,
    state.tabs,
    nav.modeTabs,
  );
  return (
    <>
      <ReviewBottomChrome
        navigationInline={navigationInline}
        stripTabs={
          state.mode === "git" && state.commitTarget ? commitFileTabs(commitPaths) : nav.modeTabs
        }
        activeTabKey={nav.activeTabKey}
        onActivateTab={nav.activateOrCollapseTab}
        onBeforeTouchActivate={state.navigationTouchGuard.arm}
        onRequestCloseTab={nav.requestCloseTab}
        onRequestCloseOthers={(key, anchor) => {
          navigationHaptic();
          state.setTabCloseRequest({ kind: "others", key, anchor });
        }}
        onRequestCloseAll={(anchor) => {
          navigationHaptic();
          state.setTabCloseRequest({ kind: "all", anchor });
        }}
        onTogglePinTab={nav.togglePinTab}
        onReorderTabs={nav.reorderTabs}
        mode={state.mode}
        target={state.target}
        navigationHistoryCount={state.navigationHistory.length}
        navigationForwardCount={state.navigationForwardHistory.length}
        onNavigateBack={nav.navigateBack}
        onNavigateForward={nav.navigateForward}
        targetIsReviewed={progress.targetIsReviewed}
        currentRevision={state.currentRevision}
        onToggleReviewed={progress.toggleReviewed}
        settings={settings}
        markdownPreview={state.markdownPreview}
        onToggleMarkdownPreview={() => state.setMarkdownPreview((value) => !value)}
        reviewIndex={nav.reviewIndex}
        onMoveReview={nav.moveReview}
        slotRefs={state.slotRefs}
        outlineOpen={state.outlineOpen}
        onOpenOutline={() => {
          navigationHaptic();
          state.setOutlineOpen(true);
        }}
        drawerOpen={state.drawerOpen}
        displayedChangeCount={ctx.displayedChangeCount}
        onToggleDrawer={() => state.setToggleDrawerRequest((value) => value + 1)}
        repositoryBranch={state.repositoryContext?.branch}
        changeCount={state.changeCount}
        projectCodeContext={projectCodeContext}
        contextLabel={ctx.contextLabel}
        currentSession={binding.currentSession}
        currentProject={ctx.currentProject}
        hasWorkspace={Boolean(workspace)}
        workspaceSessionId={workspace?.sessionId}
        currentMachineId={ctx.currentMachineId}
        onOpenContextSwitcher={ctx.openContextSwitcher}
        onActivateReviewMode={ctx.activateReviewMode}
        contextReturnSession={ctx.contextReturnSession}
        onReturnToSessionContext={ctx.returnToSessionContext}
        canSelectRemoteReview={Boolean(
          !projectCodeContext &&
            workspace?.sessionId &&
            typeof syncedReview.remote_selected === "boolean",
        )}
        remoteReviewNumber={syncedReview.remote_review?.number}
        onSelectRemoteReview={() => {
          if (!workspace?.sessionId) return;
          state.setCloseRequest((value) => value + 1);
          binding.mutateMobileReview(workspace.sessionId, "selectRemoteReview", { selected: true });
        }}
        tabCloseRequest={state.tabCloseRequest}
        tabCloseTitle={tabCloseTitle}
        tabCloseDetail={tabCloseDetail}
        tabCloseAction={tabCloseAction}
        onDismissTabClose={() => state.setTabCloseRequest(undefined)}
        onConfirmTabClose={nav.confirmTabCloseRequest}
      />
      <ReviewContextSheet
        open={state.sessionSwitcherOpen}
        onClose={() => state.setSessionSwitcherOpen(false)}
        directoryEditing={state.directoryEditing}
        onDirectoryEditingChange={state.setDirectoryEditing}
        onUseDefaultDirectory={ctx.openDefaultDirectory}
        currentDirectory={
          workspace
            ? projectCodeContext?.sessionId.startsWith("workspace::") ||
              projectCodeContext?.sessionId.startsWith("worktree::")
              ? projectCodeContext.sessionId
              : `session::${workspace.sessionId}`
            : undefined
        }
        sessionListRef={state.sessionListRef}
        contextError={state.contextError}
        onClearContextError={() => state.setContextError(undefined)}
        contextTab={state.contextTab}
        onContextTabChange={state.setContextTab}
        boundContexts={ctx.boundContexts}
        viewedContext={ctx.viewedContext}
        currentSession={binding.currentSession}
        sessionBindings={binding.sessionReview.bindings}
        projectCodeContext={projectCodeContext}
        workspaceCwd={workspace?.cwd}
        repositoryBranch={state.repositoryContext?.branch}
        activeSessionId={binding.activeSessionId}
        sessions={binding.sessions}
        linkedSessions={ctx.linkedSessions}
        contextProjects={ctx.contextProjects}
        selectedContextProject={ctx.selectedContextProject}
        currentContextProject={ctx.currentContextProject}
        onSelectContextProjectKey={state.setContextProjectKey}
        onOpenBoundContext={ctx.openBoundContext}
        onBindContext={(sessionId, context) => mutateReviewState(sessionId, "bind", { context })}
        onUnbindContext={(sessionId, context) =>
          mutateReviewState(sessionId, "unbind", { context })
        }
        onSwitchSession={ctx.switchSession}
        onOpenLinkedSession={ctx.openLinkedSession}
        onOpenProjectTarget={ctx.openProjectTarget}
      />
    </>
  );
}

function ReviewAppShell(props: ReviewAppShellProps): React.JSX.Element {
  const { binding, state, nav, ctx, progress, selection, settings, callbacks } = props;
  const { workspace, workspaceIdentity, projectCodeContext, syncedReview } = binding;
  const navigationInline = !!workspace && state.target.kind === "changes" && !state.commitTarget;
  const preferredGitComparison =
    syncedReview.comparison === undefined ? undefined : syncedReview.comparison || null;

  return (
    <ReviewDrawerShell
      onOpenChange={callbacks.handleDrawerOpenChange}
      closeRequest={state.closeRequest}
      toggleRequest={state.toggleDrawerRequest}
      navigationInline={navigationInline}
      inlineContainer={state.inlineNavigationContainer}
      onPointerDownCapture={state.navigationTouchGuard.onPointerDownCapture}
      onClickCapture={state.navigationTouchGuard.onClickCapture}
      drawer={
        <ReviewDrawerContent
          mode={state.mode}
          workspaceIdentity={workspaceIdentity}
          workspace={workspace}
          sourceTargetPath={state.sourceTarget?.path}
          dataRevision={state.dataRevision}
          contextLabel={ctx.contextLabel}
          navigationInline={navigationInline}
          inlineActionsContainer={state.documentSlots.inlineActions}
          reviewedMarks={progress.reviewedMarks}
          gitComparison={state.gitComparison}
          preferredGitComparison={preferredGitComparison}
          machineLabel={ctx.currentMachineInventory?.display_name ?? ctx.currentMachineId}
          reviewRootPath={ctx.reviewRootPath}
          sessions={binding.sessions}
          currentMachineId={ctx.currentMachineId}
          onOpenFile={nav.openSource}
          onOpenDiff={nav.openDiff}
          onOpenCommit={nav.openCommit}
          onCloseDrawer={() => state.setCloseRequest((value) => value + 1)}
          onRevision={callbacks.adoptManifestRevision}
          onComparisonChange={callbacks.changeGitComparison}
          onComparisonResolved={callbacks.adoptGitComparison}
          onChanges={state.setGitQueue}
          onOpenSession={ctx.switchSession}
          onOpenWorktree={
            ctx.openableWorktreeProject
              ? (path) =>
                  ctx.openBoundContext(
                    worktreeContextId(
                      ctx.openableWorktreeProject!.machineId,
                      ctx.openableWorktreeProject!.workspaceId,
                      path,
                    ),
                  )
              : undefined
          }
          linkedSession={
            !projectCodeContext && ctx.linkedSessions[0]
              ? {
                  title: ctx.linkedSessions[0].title,
                  onOpen: () => ctx.openLinkedSession(ctx.linkedSessions[0]!),
                }
              : undefined
          }
          onOpenPull={
            workspace?.sessionId &&
            !projectCodeContext &&
            typeof syncedReview.remote_selected === "boolean"
              ? ctx.openRepositoryPull
              : undefined
          }
        />
      }
    >
      <Stack
        sx={{
          height: "100%",
          minWidth: 0,
          bgcolor: "background.default",
          color: "text.primary",
          pt: "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance))",
        }}
      >
        <ReviewAppShellDocument
          binding={binding}
          state={state}
          nav={nav}
          ctx={ctx}
          selection={selection}
          requestBufferRecovery={callbacks.requestBufferRecovery}
        />
        <ReviewAppShellChrome
          binding={binding}
          state={state}
          nav={nav}
          ctx={ctx}
          progress={progress}
          settings={settings}
          navigationInline={navigationInline}
        />
      </Stack>
    </ReviewDrawerShell>
  );
}

function useReviewAppCallbacks(
  binding: ReturnType<typeof useReviewWorkspaceBinding>,
  state: ReturnType<typeof useReviewEditorState>,
  onDrawerOpenChange: (open: boolean) => void,
) {
  const requestBufferRecovery = useCallback((): void => {
    state.setBufferRecoveryRequest((request) => request + 1);
  }, []);
  const adoptManifestRevision = useCallback((revision: string): void => {
    state.manifestRevision.current = revision;
  }, []);
  const handleDrawerOpenChange = useCallback(
    (open: boolean): void => {
      state.setDrawerOpen(open);
      onDrawerOpenChange(open);
    },
    [onDrawerOpenChange],
  );
  const adoptGitComparison = useCallback(
    (comparison: string | null): void => {
      state.setGitComparison(comparison);
      state.setGitQueue([]);
      state.setDiffTarget(undefined);
      state.setCurrentRevision(undefined);
      if (binding.workspace?.sessionId) invalidateDiffCache(binding.workspace.sessionId);
    },
    [binding.workspace?.sessionId],
  );
  const comparisonStateId = binding.workspace
    ? reviewStateKey(binding.boundWorkspace?.sessionId, binding.workspace.sessionId)
    : undefined;
  const changeGitComparison = useCallback(
    (comparison: string | null): void => {
      adoptGitComparison(comparison);
      if (comparisonStateId) {
        mutateReviewState(comparisonStateId, "setComparison", { comparison: comparison ?? "" });
      }
    },
    [adoptGitComparison, comparisonStateId],
  );
  return {
    requestBufferRecovery,
    adoptManifestRevision,
    handleDrawerOpenChange,
    adoptGitComparison,
    changeGitComparison,
  };
}

export function ReviewApp({
  active: surfaceActive,
  onDrawerOpenChange,
}: {
  active: boolean;
  onDrawerOpenChange: (open: boolean) => void;
}): React.JSX.Element {
  const binding = useReviewWorkspaceBinding(surfaceActive, onDrawerOpenChange);
  const controlPlaneActivity = useControlPlaneSessionActivity(binding.workspace?.sessionId);
  const settings = useReviewSettings();
  const state = useReviewEditorState(
    binding.workspaceIdentity,
    binding.workspace?.sessionId,
    binding.activeSessionId,
  );
  const leasedPath =
    binding.remoteSelected || state.target.kind === "changes" ? undefined : state.target.path;

  const callbacks = useReviewAppCallbacks(binding, state, onDrawerOpenChange);
  const selection = useReviewSelectionActions({
    activeSessionId: binding.activeSessionId,
    currentSession: binding.currentSession,
    machineInventories: binding.machineInventories,
    projectCodeCwd: binding.projectCodeContext?.cwd,
    sessions: binding.sessions,
  });
  useReviewBufferLease({
    workspaceSessionId: binding.workspace?.sessionId,
    leasedPath,
    bufferMode: state.bufferMode,
    bufferRecoveryRequest: state.bufferRecoveryRequest,
    dataRevision: state.dataRevision,
    targetKind: state.target.kind,
    setLanguageData: state.setLanguageData,
  });
  useReviewManifestSync({
    active: binding.active,
    workspaceSessionId: binding.workspace?.sessionId,
    workspaceIdentity: binding.workspaceIdentity,
    gitComparison: state.gitComparison,
    manifestRefreshRequest: state.manifestRefreshRequest,
    controlPlaneActivity,
    manifestRevision: state.manifestRevision,
    setManifestRefreshRequest: state.setManifestRefreshRequest,
    setBufferSelection: state.setBufferSelection,
    setChangeCount: state.setChangeCount,
    setRepositoryContext: state.setRepositoryContext,
    setDataRevision: state.setDataRevision,
    setGitQueue: state.setGitQueue,
  });
  useReviewSyncedStateEffects(binding, state);

  const nav = useReviewCodeNavigation({
    ...state,
    workspace: binding.workspace,
    currentSession: binding.currentSession,
    explicitProjectContext: binding.explicitProjectContext,
    directoryValue: binding.directoryValue,
    setReadingDefault: binding.setReadingDefault,
    mutateMobileReview: binding.mutateMobileReview,
  });
  const progress = useReviewProgressState({
    workspaceSessionId: binding.workspace?.sessionId,
    target: state.target,
    gitQueue: state.gitQueue,
    currentRevision: state.currentRevision,
    reviewProgress: state.reviewProgress,
    setReviewProgress: state.setReviewProgress,
    mutateMobileReview: binding.mutateMobileReview,
  });
  const ctx = useReviewContextActions({
    ...state,
    activeSessionId: binding.activeSessionId,
    boundSessionId: binding.boundWorkspace?.sessionId,
    sessions: binding.sessions,
    currentSession: binding.currentSession,
    machineInventories: binding.machineInventories,
    executionMachineId: binding.execution?.machineId,
    executionState: binding.execution?.state,
    sessionMachineId: binding.sessionMachine?.id,
    sessionRegisteredWorkspaceId: binding.sessionRegisteredWorkspace?.id,
    sessionLocation: binding.sessionLocation,
    sessionBindings: binding.sessionReview.bindings,
    directoryDefaultValue: binding.directoryDefault?.value,
    explicitProjectContext: binding.explicitProjectContext,
    projectCodeContext: binding.projectCodeContext,
    workspace: binding.workspace,
    gitQueueLength: state.gitQueue.length,
    setProjectCodeContext: binding.setProjectCodeContext,
    setReadingDefault: binding.setReadingDefault,
    mutateMobileReview: binding.mutateMobileReview,
  });

  if (binding.remoteSelected && binding.workspace?.sessionId) {
    const sessionId = binding.workspace.sessionId;
    return (
      <RemoteReviewApp
        key={sessionId}
        context={sessionId}
        title={binding.currentSession?.title ?? "Session"}
        binding={binding.syncedReview.remote_review}
        active={surfaceActive}
        onBind={(nextBinding) =>
          binding.mutateMobileReview(sessionId, "setRemoteReview", { binding: nextBinding })
        }
        marks={{
          progress: state.reviewProgress,
          mark: (key, mark) => {
            state.setReviewProgress((current) => {
              const next = { ...current };
              if (mark === null) delete next[key];
              else next[key] = mark;
              return next;
            });
            binding.mutateMobileReview(sessionId, "markReviewed", { key, revision: mark });
          },
        }}
        onLocal={() =>
          binding.mutateMobileReview(sessionId, "selectRemoteReview", { selected: false })
        }
      />
    );
  }

  return (
    <ReviewAppShell
      binding={binding}
      state={state}
      nav={nav}
      ctx={ctx}
      progress={progress}
      selection={selection}
      settings={settings}
      callbacks={callbacks}
    />
  );
}

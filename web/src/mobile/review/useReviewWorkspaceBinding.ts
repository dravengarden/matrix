import { useCallback, useEffect, useState } from "react";
import { useActiveSessionId, useActiveWorkspaceBinding } from "../../controlPlane";
import { registeredReviewWorkspace, sessionReviewLocation } from "../../review/reviewContextModel";
import {
  inheritedReviewDirectory,
  resolveReviewDirectory,
  reviewCodeContext,
  reviewStateKey,
} from "../../reviewDirectoryDefault";
import { sessionExecution } from "../../sessionExecution";
import {
  mutateMobileReview as mutateReviewState,
  reviewStateReady,
  useMobileReviewState,
  useStoreSelector,
} from "../../store";
import { useReviewOpenRequest } from "../../useReviewOpenRequest";
import type { ReviewProjectCodeContext } from "./useReviewContextActions";

export function useReviewWorkspaceBinding(
  surfaceActive: boolean,
  onDrawerOpenChange: (open: boolean) => void,
) {
  const boundWorkspace = useActiveWorkspaceBinding();
  const activeSessionId = useActiveSessionId();
  const sessions = useStoreSelector((snapshot) => snapshot.sessions);
  const currentSession = sessions.find((session) => session.id === boundWorkspace?.sessionId);
  const execution = currentSession ? sessionExecution(currentSession) : undefined;
  const executionUsable = execution?.state === "ready" || execution?.state === "local";
  const machineInventories = useStoreSelector((snapshot) => snapshot.machines);
  const sessionMachine = machineInventories.find((machine) =>
    execution?.machineId
      ? machine.id === execution.machineId
      : execution?.state === "unavailable"
        ? false
        : machine.local,
  );
  const sessionRegisteredWorkspace = currentSession
    ? registeredReviewWorkspace(
        currentSession,
        (sessionMachine?.workspaces ?? []).map((workspace) => ({
          id: workspace.id,
          displayName: workspace.display_name,
          canonicalPath: workspace.canonical_path,
        })),
      )
    : undefined;
  const sessionLocation = currentSession
    ? sessionReviewLocation(currentSession, sessionRegisteredWorkspace)
    : undefined;
  const folderTree = useStoreSelector((state) => state.sessionFolders);
  const sessionReview = useMobileReviewState(currentSession?.id);
  const defaultsReady = useStoreSelector(
    (state) =>
      state.sessionFoldersReady &&
      (!currentSession || reviewStateReady(state, currentSession.id)),
  );
  const mutateMobileReview: typeof mutateReviewState = useCallback(
    (context, name, args) =>
      mutateReviewState(reviewStateKey(boundWorkspace?.sessionId, context), name, args),
    [boundWorkspace?.sessionId],
  );
  const directoryDefault = currentSession
    ? inheritedReviewDirectory(currentSession, folderTree, sessionReview.directory)
    : undefined;
  const [readingDefault, setReadingDefault] = useState<{
    owner: string;
    value: string | null | undefined;
  }>();
  const directoryValue =
    readingDefault?.owner === currentSession?.id && readingDefault
      ? readingDefault.value
      : directoryDefault?.value;
  const resolvedDirectory = !defaultsReady
    ? { error: "Loading directory defaults…" }
    : currentSession
      ? resolveReviewDirectory(directoryValue, currentSession, sessions, machineInventories)
      : {};
  const boundCodeWorkspace = boundWorkspace
    ? { ...boundWorkspace, cwd: executionUsable ? (execution?.cwd ?? "") : "" }
    : null;
  const [selectedProjectContext, setProjectCodeContext] = useState<ReviewProjectCodeContext>();
  useReviewOpenRequest(currentSession?.id, () => {
    if (!currentSession) return;
    setProjectCodeContext(undefined);
    setReadingDefault({ owner: currentSession.id, value: `session::${currentSession.id}` });
  });
  // A context override belongs to the session in which it was selected. Never
  // issue even one read for that project under a newly selected session.
  const explicitProjectContext =
    selectedProjectContext?.ownerSessionId === (boundWorkspace?.sessionId ?? null)
      ? selectedProjectContext
      : undefined;
  const { project: projectCodeContext, workspace } = reviewCodeContext({
    explicit: explicitProjectContext,
    resolved: resolvedDirectory,
    ownerSessionId: boundWorkspace?.sessionId ?? null,
    bound: boundCodeWorkspace,
    executionUsable,
  });
  const workspaceIdentity = workspace
    ? JSON.stringify([
        workspace.sessionId,
        workspace.cwd,
        projectCodeContext?.machineId ?? execution?.machineId,
      ])
    : undefined;
  const syncedReview = useMobileReviewState(
    workspace ? reviewStateKey(boundWorkspace?.sessionId, workspace.sessionId) : undefined,
  );
  // Pin the preference while a file is open. Parent edits update the default
  // shown in settings without reinterpreting a relative tab in a new root.
  useEffect(() => {
    if (
      defaultsReady &&
      surfaceActive &&
      currentSession &&
      workspace &&
      !explicitProjectContext &&
      (syncedReview.active || syncedReview.remote_selected)
    ) {
      setReadingDefault((previous) =>
        previous?.owner === currentSession.id
          ? previous
          : { owner: currentSession.id, value: directoryValue },
      );
    }
  }, [
    defaultsReady,
    surfaceActive,
    currentSession?.id,
    workspaceIdentity,
    syncedReview.active,
    syncedReview.remote_selected,
    directoryValue,
    explicitProjectContext,
  ]);
  const remoteSelected = !projectCodeContext && syncedReview.remote_selected === true;
  const active = surfaceActive && !remoteSelected;
  useEffect(() => {
    if (remoteSelected) onDrawerOpenChange(false);
  }, [remoteSelected, onDrawerOpenChange]);

  return {
    boundWorkspace,
    activeSessionId,
    sessions,
    currentSession,
    execution,
    machineInventories,
    sessionMachine,
    sessionRegisteredWorkspace,
    sessionLocation,
    sessionReview,
    mutateMobileReview,
    directoryDefault,
    setReadingDefault,
    directoryValue,
    resolvedDirectory,
    setProjectCodeContext,
    explicitProjectContext,
    projectCodeContext,
    workspace,
    workspaceIdentity,
    syncedReview,
    remoteSelected,
    active,
  };
}

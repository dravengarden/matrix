import { useMediaQuery, useTheme } from "@mui/material";
import { useCallback, useRef, useState } from "react";
import { useApprovalDockOwns } from "../approvalDockStore";
import { useCallApproval } from "../callApproval";
import { useInstallRequest } from "../installRequest";
import { composerSessionSlice, sameComposerSessionSlice } from "../composerSessionSlice";
import { composerTimelineSlice, sameComposerTimelineSlice, shouldShowPlanDock } from "../composerTimelineSlice";
import { useComposerToolbar } from "../composerToolbarConfig";
import { useNavbarAtBottom } from "../navbarSettings";
import { usePromptSuggestion } from "../promptSuggestions";
import { useReadingSettings } from "../readingSettings";
import { useHandedOff } from "../sessionHistory";
import { type QueuedMessage, useConnected, useStoreSelector } from "../store";

const EMPTY_QUEUED_MESSAGES: QueuedMessage[] = [];

export function useComposerStoreSlices(sessionId: string) {
  const draftList = useStoreSelector(
    (snapshot) => snapshot.drafts.get(sessionId) ?? EMPTY_QUEUED_MESSAGES,
  );
  const sessionState = useStoreSelector(
    (snapshot) => composerSessionSlice(snapshot.sessions, sessionId, snapshot.sessionsById),
    sameComposerSessionSlice,
  );
  const supportsCurrentTurn = useStoreSelector(
    (snapshot) =>
      snapshot.sessionsById.get(sessionId)?.supports_current_turn === true,
  );
  const timelineState = useStoreSelector(
    (snapshot) => composerTimelineSlice(snapshot.timelines.get(sessionId), sessionId),
    sameComposerTimelineSlice,
  );
  const plan = timelineState.plan;
  const pendingPermission = timelineState.pendingPermission;
  const callApproval = useCallApproval(sessionId);
  const installRequest = useInstallRequest(sessionId);
  const approvalDocked = useApprovalDockOwns(
    pendingPermission || callApproval || installRequest ? sessionId : null,
  );
  const [dismissedPlanKey, setDismissedPlanKey] = useState<string | null>(null);
  const planKey = plan?.key ?? null;
  const dismissPlan = useCallback((): void => {
    if (planKey !== null) setDismissedPlanKey(planKey);
  }, [planKey]);
  const firstSeq = useStoreSelector((snapshot) => snapshot.timelines.get(sessionId)?.[0]?.seq ?? null);
  const floor = useRef({ sessionId, cleared: timelineState.contextClearedSeq, seq: firstSeq });
  if (floor.current.sessionId !== sessionId || timelineState.contextClearedSeq > floor.current.cleared) {
    floor.current = { sessionId, cleared: timelineState.contextClearedSeq, seq: firstSeq };
  } else if (floor.current.seq === null) {
    floor.current.seq = firstSeq;
  }
  const showPlan = shouldShowPlanDock({ plan, dismissedPlanKey, initialFloorSeq: floor.current.seq });
  const theme = useTheme();
  const compact = useMediaQuery(theme.breakpoints.down("lg"));
  const mobileToolbarIds = useComposerToolbar();
  const [mobileQueuedEditing, setMobileQueuedEditing] = useState(false);
  const [mobileDraftEditing, setMobileDraftEditing] = useState(false);
  const mobilePendingEditing = mobileQueuedEditing || mobileDraftEditing;
  const handedOff = useHandedOff(sessionId);
  const navbarAtBottom = useNavbarAtBottom();
  const { padding } = useReadingSettings();
  // A tab that missed the live clear must not keep offering a suggestion the
  // session has switched off (Codex `prompt-suggestions`).
  const suggestionsOff = useStoreSelector((snapshot) =>
    snapshot.configOptions.get(sessionId)?.some((option) =>
      option.id === "prompt-suggestions" && option.currentValue === "off"
    ) === true
  );
  const heldPrompt = usePromptSuggestion(sessionId);
  const predictedPrompt = suggestionsOff ? null : heldPrompt;
  const serverConnected = useConnected();
  return {
    draftList,
    sessionState,
    supportsCurrentTurn,
    timelineState,
    plan,
    pendingPermission,
    callApproval,
    installRequest,
    approvalDocked,
    dismissPlan,
    showPlan,
    compact,
    mobileToolbarIds,
    mobileQueuedEditing,
    setMobileQueuedEditing,
    mobileDraftEditing,
    setMobileDraftEditing,
    mobilePendingEditing,
    handedOff,
    navbarAtBottom,
    padding,
    predictedPrompt,
    serverConnected,
  };
}

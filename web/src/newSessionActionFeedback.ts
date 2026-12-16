export interface NewSessionActionFeedbackInput {
  targetLabel: string;
  queued: number;
  forkOnly: boolean;
  allowFork: boolean;
  canReplace: boolean;
  canFork: boolean;
  samePlacement: boolean;
  forkMode: "fork" | "linked";
  submittedRunning: boolean;
  forkWaits: boolean;
  unresolved: boolean;
  changedElsewhere: boolean;
  busy: boolean;
  selectedTurn: boolean;
  full: boolean;
  placementReady: boolean;
  legacy: boolean;
  subscriptionAllowed: boolean;
  validPreset: boolean;
  overridesReady: boolean;
}

export interface NewSessionActionFeedback {
  replaceDetail: string;
  forkDetail: string;
  replaceReason: string | undefined;
  forkReason: string | undefined;
}

function targetReadinessReason(
  input: Pick<
    NewSessionActionFeedbackInput,
    "placementReady" | "legacy" | "subscriptionAllowed" | "validPreset" | "overridesReady"
  >,
  actionLabel: "replace" | "fork",
): string {
  if (!input.placementReady) {
    return actionLabel === "replace"
      ? "Choose a project and Machine for the new agent"
      : "Choose a project and Machine";
  }
  if (input.legacy && !input.subscriptionAllowed) {
    return "Choose an available account for this agent";
  }
  if (input.legacy && !input.validPreset) {
    return "Choose an available preset for this agent";
  }
  if (input.legacy && !input.overridesReady) {
    return "Check the target agent options";
  }
  return `Choose an agent and project to ${actionLabel}`;
}

export function buildNewSessionActionFeedback(
  input: NewSessionActionFeedbackInput,
): NewSessionActionFeedback {
  const queueClause =
    input.queued > 0
      ? ` · carries ${input.queued === 1 ? "1 queued message" : `${input.queued} queued messages`} & drafts`
      : "";
  const replaceDetail = `Replace: new ${input.targetLabel} session takes over on next prompt${queueClause} · original → Trash`;
  const forkDetail = input.samePlacement
    ? `Fork: ${input.forkMode === "fork" ? "conversation copy" : "handoff digest"} · original kept`
    : "Fork needs this project and Machine";

  let replaceReason: string | undefined;
  if (!input.forkOnly && !input.canReplace) {
    if (input.submittedRunning) {
      replaceReason = "Wait for the submitted message to finish";
    } else if (input.unresolved) {
      replaceReason = "Resolve the interrupted send before replacing";
    } else if (input.changedElsewhere) {
      replaceReason = "Context changed elsewhere — reload to continue";
    } else if (input.busy) {
      replaceReason = "Saving context changes…";
    } else if (input.selectedTurn) {
      replaceReason = "Clear the selected fork point to replace";
    } else if (input.full) {
      replaceReason = "Too many linked sessions — remove one to replace";
    } else {
      replaceReason = targetReadinessReason(input, "replace");
    }
  }

  let forkReason: string | undefined;
  if (input.allowFork && !input.canFork) {
    if (input.forkWaits) {
      forkReason = input.queued
        ? "Wait for queued messages to be sent or removed"
        : "Wait for the current turn";
    } else if (!input.samePlacement) {
      forkReason = "Fork needs this project and Machine";
    } else if (input.unresolved) {
      forkReason = "Resolve the interrupted send before forking";
    } else if (input.changedElsewhere) {
      forkReason = "Context changed elsewhere — reload to continue";
    } else if (input.busy) {
      forkReason = "Saving context changes…";
    } else {
      forkReason = targetReadinessReason(input, "fork");
    }
  }

  return { replaceDetail, forkDetail, replaceReason, forkReason };
}

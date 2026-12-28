import type { RenderItem } from "./derive";
import { joinedSession } from "./joinedSession";

// Option identifiers are opaque. Only the request describes what the chosen option did.
export function permissionVerdict(item: Extract<RenderItem, { kind: "permission" }>, sessionId: string): string {
  if (item.endedUnanswered) return "Ended without an answer";
  const matches = item.options.filter((option) => option.optionId === item.chosen);
  const choice = matches[0];
  const question = item.requestKind === "question";
  if (matches.length > 1) return "Decision unavailable";
  if (!choice?.kind && !joinedSession(sessionId)) {
    // Preserve historical wording for older recordings without an option kind.
    const rejected = item.chosen?.toLowerCase().startsWith("reject");
    if (question) return rejected ? "Declined" : "Answered";
    return (rejected ? "Rejected" : "Allowed") + (item.chosen ? `: ${item.chosen}` : "");
  }
  switch (choice?.kind) {
    case "allow_once":
      return question ? "Answered" : "Allowed once";
    case "allow_always":
      return question ? "Answered" : "Always allowed";
    case "reject_once":
      return question ? "Declined" : "Rejected once";
    case "reject_always":
      return question ? "Declined" : "Always rejected";
    default:
      return choice?.name?.trim() || "Decision unavailable";
  }
}

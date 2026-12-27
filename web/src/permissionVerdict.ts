import type { RenderItem } from "./derive";

// Option identifiers are opaque. Only the request describes what the chosen option did.
export function permissionVerdict(item: Extract<RenderItem, { kind: "permission" }>): string {
  const matches = item.options.filter((option) => option.optionId === item.chosen);
  const choice = matches[0];
  if (matches.length !== 1 || !choice) return "Decision unavailable";
  const question = item.requestKind === "question";
  switch (choice.kind) {
    case "allow_once":
      return question ? "Answered" : "Allowed once";
    case "allow_always":
      return question ? "Answered" : "Always allowed";
    case "reject_once":
      return question ? "Declined" : "Rejected once";
    case "reject_always":
      return question ? "Declined" : "Always rejected";
    default:
      return choice.name?.trim() || "Decision unavailable";
  }
}

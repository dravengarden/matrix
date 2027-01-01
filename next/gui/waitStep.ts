import { gone, keptStop } from "./reload.ts";
import { isTruthy } from "./truth.ts";
import type { T_Summary } from "../crates/service/contract.generated.ts";

// Only a known automatic step may replace the warning. In particular a missing
// Pack, a paused queue, manual resume, offline recovery, account holds and
// unconfirmed effects must keep their original explanations and actions.
export function waitStep(row: T_Summary, reasons: ReadonlySet<string>): string | undefined {
  const { start, issue } = row;
  if (reasons.size > 1 || isTruthy(row.holds?.length) || row.again === "held" ||
      start.tag === "unknown" || start.tag === "refused") return;
  const [reason] = reasons;
  if ((reason == null || reason === "")) {
    if (start.tag === "starting") return row.again === "going" ? "Resuming the agent" : "Starting the agent";
    return;
  }
  if (row.again === "going" && issue?.state === "waiting" && issue.input_id.startsWith("worker:") && reason === issue.reason)
    return "Resuming the agent";
  // The turn still counts, so the bar of an interrupted one comes later.
  if (reason === keptStop(row)) return "Stop is kept until the Machine is back";
  if (gone(row) && row.activity !== "idle")
    return reason.startsWith("Stop is kept") ? "Stop is kept. The turn ends within a minute"
      : "The agent is gone. The turn is interrupted within a minute";
  if (start.tag === "held" && reason === start.reason) {
    if (reason === "Preparing the session Git worktree on the Machine.") return "Preparing the Git worktree";
    if (reason === "Waiting for login confirmation before starting.") return "Waiting for sign-in confirmation";
  }
  if (start.tag === "waiting" && reason === start.reason) {
    if (reason === "Waiting to restart after hibernation.") return "Waking the agent";
    if (reason === "waiting for admission") return "Waiting to start";
    if (reason.startsWith("Waiting for a free start place. Occupied by ")) return "Waiting for a free session slot";
    if (reason.startsWith("Waiting for hourly start limit")) return "Waiting for the hourly start limit to reset";
    if (reason === "Waiting for the next permitted start." || reason.startsWith("Waiting for start pacing"))
      return "Waiting for the next start slot";
  }
  switch (reason) {
    case "waiting for Machine connection": return "Waiting for the Machine to reconnect";
    case "waiting for the Machine network check": return "Checking the Machine connection";
    case "Recovering the original workspace on the code Machine.": return "Restoring the workspace";
    case "Checking the original workspace on the code Machine before continuing.": return "Checking the workspace";
    case "Wait for this Steer to finish before steering again.": return "Waiting for the previous Steer";
    case "Waiting for evaluation.": return "Checking the request";
    case "Waiting for the worker to confirm model and effort before the next prompt.":
    case "Waiting for the worker to confirm the access mode before the next prompt.":
      if (issue?.state === "waiting") return "Waiting for the agent to confirm settings";
  }
  return undefined;
}

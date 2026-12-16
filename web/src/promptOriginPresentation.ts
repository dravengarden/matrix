import { providerPresentation } from "./providerPresentation";
import type { PromptOrigin } from "./promptOrigin";

export function originProviderId(
  origin: PromptOrigin,
  sessionProvider: string,
): string {
  return origin.provider || sessionProvider;
}

/** Short, human-facing sender name for an agent-origin prompt. */
export function agentOriginDisplayName(
  providerId: string,
  providerVersion?: string,
  providerDigest?: string,
): string {
  return providerPresentation(providerId, providerVersion, providerDigest).agent;
}

export function matrixOriginCaption(origin: PromptOrigin): string {
  if (origin.source === "superagent") return "Super-agent follow-up";
  if (origin.source === "code_intelligence") return "Code intelligence after an edit";
  if (origin.source === "agent_message") return "Message from another agent";
  if (origin.source === "session_notice") return "Another session finished your message";
  if (origin.source === "auto-resume") return "Auto-resumed the interrupted turn";
  if (origin.source === "schedule") return "Scheduled wakeup";
  return `Matrix · ${origin.source}`;
}

export function agentOriginSourceLabel(origin: PromptOrigin): string {
  return origin.source === "runtime" ? "runtime" : origin.source;
}

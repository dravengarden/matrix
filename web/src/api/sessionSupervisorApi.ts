import { apiFetch, apiFetchJson, apiFetchText } from "./httpClient";

export interface UsableAgentFact {
  readonly agentId: string;
  readonly name: string;
  readonly providerId: string;
  readonly accountId: string;
}

export interface ActiveDelegatedBlock {
  readonly childSessionId: string;
  readonly childTitle: string;
  readonly promptId: string;
  readonly taskId: string | null;
  readonly startedAtMs: number;
  readonly waitingMs: number;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
}

export interface SupervisorNotice {
  readonly caseKind: "session_quota_hold" | "delegated_quota_hold" | string;
  readonly causeId: string;
  readonly causeEpoch: string;
  readonly accountId: string | null;
  readonly providerId: string | null;
  readonly quotaGroup: string | null;
  readonly reason: string;
  readonly resetAtMs: number | null;
  readonly usableAgents: readonly UsableAgentFact[];
  readonly delegatedChildren: readonly ActiveDelegatedBlock[];
}

export type SupervisorStatus =
  | "off"
  | "watching"
  | "blocked"
  | "disabled_globally"
  | "unavailable";

export interface SessionSupervisorView {
  readonly global_enabled: boolean;
  readonly enabled: boolean;
  readonly eligible: boolean;
  readonly status: SupervisorStatus;
  readonly pack_available: boolean;
  readonly notice?: SupervisorNotice | null;
}

function supervisorUrl(sessionId: string): string {
  return `/api/sessions/${encodeURIComponent(sessionId)}/supervisor`;
}

async function responseErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const text = (await apiFetchText(response)).trim();
    return text || `${fallback} (${String(response.status)})`;
  } catch {
    return `${fallback} (${String(response.status)})`;
  }
}

export async function fetchSessionSupervisor(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionSupervisorView> {
  const response = await apiFetch(supervisorUrl(sessionId), signal ? { signal } : undefined);
  if (!response.ok) {
    throw new Error(await responseErrorMessage(response, "Supervisor status failed"));
  }
  return apiFetchJson<SessionSupervisorView>(response);
}

export async function saveSessionSupervisorOptIn(
  sessionId: string,
  enabled: boolean,
): Promise<SessionSupervisorView> {
  const response = await apiFetch(supervisorUrl(sessionId), {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ enabled }),
  });
  if (!response.ok) {
    throw new Error(await responseErrorMessage(response, "Could not update supervisor"));
  }
  return apiFetchJson<SessionSupervisorView>(response);
}

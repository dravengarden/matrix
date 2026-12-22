import type { AgentBinding } from "../api/agents";
import { apiFetch, apiFetchText, apiParseJson } from "../api/httpClient";
import { AuthApiError } from "../auth/authApi";

export type AutomationApprovalAction = "approve" | "reject" | "resume_circuit" | "archive";

export interface AutomationDeepLinkTarget {
  automationId: string;
  intentId?: string;
  runId?: string;
}

export interface AutomationRecordDto extends AgentBinding {
  id: string;
  slug: string;
  title: string;
  description: string;
  state: string;
  pause_epoch: number;
  circuit_open_latched?: boolean;
  active_revision_id?: string | null;
  pending_revision_id?: string | null;
  /** Why the pending revision cannot be approved and must be staged again. */
  restage_reason?: string | null;
}

export interface AutomationRevisionDto extends AgentBinding {
  id: string;
  revision_seq: number;
  approval_status: string;
  definition_digest: string;
  bundle_definition_digest?: string;
  context_tree_digest: string;
  canonical_config_json: string;
  prompt_text: string;
  context_files_json: string;
  execution_machine_id: string;
  execution_machine_fingerprint: string;
  runtime_machine_id: string;
  runtime_machine_fingerprint: string;
  workspace_id: string;
  workspace_canonical_path: string;
  execution_profile: string;
  provider_id: string;
}

export interface AutomationIntentResponse {
  intent: {
    challenge_id: string;
    automation_id: string;
    action: AutomationApprovalAction;
    revision_id: string | null;
    expected_definition_digest: string | null;
    expected_context_tree_digest: string | null;
    expected_pause_epoch: number;
    operation_id: string;
    expires_at_ms: number;
  };
  automation: AutomationRecordDto;
  revision: AutomationRevisionDto | null;
  active_revision: AutomationRevisionDto | null;
  colocated_trusted_unattended: boolean;
  colocated_trusted_unattended_enabled: boolean;
  step_up_fresh: boolean;
}

export interface AutomationRunDetailResponse {
  automation: AutomationRecordDto;
  run: {
    id: string;
    automation_id: string;
    revision_id: string;
    state: string;
    headline: string | null;
    summary_md: string | null;
    error_code: string | null;
    error_detail: string | null;
    seen_at_ms: number | null;
    created_at_ms: number;
    finished_at_ms: number | null;
  };
  revision: AutomationRevisionDto | null;
  colocated_trusted_unattended: boolean;
}

export interface ChallengeMintResponse {
  challenge_id: string;
  automation_id: string;
  action: AutomationApprovalAction;
  revision_id: string | null;
  expected_definition_digest: string | null;
  expected_context_tree_digest: string | null;
  expected_pause_epoch: number;
  operation_id: string;
  token: string;
  expires_at_ms: number;
}

export interface ContinueRunResponse {
  session_id: string;
  url: string;
}

const SAFE_ID = /^[A-Za-z0-9_-]{1,160}$/;

export function parseAutomationDeepLink(search: string): AutomationDeepLinkTarget | null {
  const params = new URLSearchParams(search);
  const automationId = params.get("automation")?.trim() ?? "";
  if (!SAFE_ID.test(automationId)) return null;
  const intentId = params.get("approval_intent")?.trim() ?? "";
  const runId = params.get("run")?.trim() ?? "";
  if (SAFE_ID.test(intentId)) {
    return { automationId, intentId };
  }
  if (SAFE_ID.test(runId)) {
    return { automationId, runId };
  }
  return null;
}

export function clearAutomationDeepLinkSearch(search: string): string {
  const params = new URLSearchParams(search);
  params.delete("automation");
  params.delete("approval_intent");
  params.delete("run");
  const rest = params.toString();
  return rest ? `?${rest}` : "";
}

export function actionEndpointPath(automationId: string, action: AutomationApprovalAction): string {
  const encoded = encodeURIComponent(automationId);
  switch (action) {
    case "approve":
      return `/api/automations/${encoded}/approve`;
    case "reject":
      return `/api/automations/${encoded}/reject`;
    case "resume_circuit":
      return `/api/automations/${encoded}/resume`;
    case "archive":
      return `/api/automations/${encoded}/archive`;
  }
}

async function fetchAutomationJson<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await apiFetch(path, {
    ...init,
    cache: "no-store",
    credentials: "same-origin",
    headers: {
      accept: "application/json",
      ...(init?.body ? { "content-type": "application/json" } : {}),
      ...init?.headers,
    },
  });
  const text = await apiFetchText(response, true);
  if (!response.ok) {
    let code: string | undefined;
    let message = response.statusText || "Request failed";
    try {
      const parsed = JSON.parse(text) as { error?: { code?: string; message?: string } };
      if (parsed.error?.code) code = parsed.error.code;
      if (parsed.error?.message) message = parsed.error.message;
    } catch {
      if (text.trim()) message = text.trim();
    }
    throw new AuthApiError(message, response.status, code);
  }
  return apiParseJson<T>(response, text);
}

export const automationApi = {
  getIntent(automationId: string, intentId: string): Promise<AutomationIntentResponse> {
    return fetchAutomationJson(
      `/api/automations/${encodeURIComponent(automationId)}/intents/${encodeURIComponent(intentId)}`,
    );
  },

  mintChallenge(
    automationId: string,
    payload: { action: AutomationApprovalAction; revision_id?: string | null; operation_id?: string },
  ): Promise<ChallengeMintResponse> {
    return fetchAutomationJson(`/api/automations/${encodeURIComponent(automationId)}/challenges`, {
      method: "POST",
      body: JSON.stringify(payload),
    });
  },

  async confirmActionWithFreshChallenge(
    automationId: string,
    payload: { action: AutomationApprovalAction; revision_id?: string | null; operation_id?: string },
  ): Promise<Record<string, unknown>> {
    const challenge = await automationApi.mintChallenge(automationId, payload);
    return fetchAutomationJson(actionEndpointPath(automationId, challenge.action), {
      method: "POST",
      body: JSON.stringify({
        challenge_id: challenge.challenge_id,
        token: challenge.token,
        operation_id: challenge.operation_id,
        expected_pause_epoch: challenge.expected_pause_epoch,
        revision_id: challenge.revision_id,
        definition_digest: challenge.expected_definition_digest,
        context_tree_digest: challenge.expected_context_tree_digest,
      }),
    });
  },

  getRun(automationId: string, runId: string): Promise<AutomationRunDetailResponse> {
    return fetchAutomationJson(
      `/api/automations/${encodeURIComponent(automationId)}/runs/${encodeURIComponent(runId)}`,
    );
  },

  markRunSeen(automationId: string, runId: string): Promise<{ run: AutomationRunDetailResponse["run"] }> {
    return fetchAutomationJson(
      `/api/automations/${encodeURIComponent(automationId)}/runs/${encodeURIComponent(runId)}/seen`,
      { method: "POST" },
    );
  },

  continueRun(automationId: string, runId: string): Promise<ContinueRunResponse> {
    return fetchAutomationJson(
      `/api/automations/${encodeURIComponent(automationId)}/runs/${encodeURIComponent(runId)}/continue`,
      { method: "POST" },
    );
  },
};

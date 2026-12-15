import type { AgentSelection, AgentBinding } from "../api/agents";
import { apiFetch, apiFetchJson, apiFetchText } from "../api/httpClient";
export type WorkspaceWorkItem = {
  id: string;
  title: string;
  projects: string[];
  recipe: string;
  blocked: boolean;
};

export type WorkspaceChoice = {
  value: string;
  label: string;
  help: string;
  project?: string;
  active_work_items: readonly WorkspaceWorkItem[];
};

export type CreateSessionRequestPayload = (
  | AgentSelection
  | { provider: string; provider_account_id: string | undefined; preset: string | undefined }
) & {
  context_sources: unknown;
  machine_id: string;
  runtime_machine_id: string | undefined;
  cwd: string;
  folder_id: string;

  initial_prompt: string | undefined;
};

export interface CreateSessionResponse extends AgentBinding {
  session_id: string;
  provider_version?: string;
  provider_generation_digest?: string;
  provider_auth_generation?: number;
  provider_account_id?: string;
  machine_id?: string;
  cwd?: string;
  execution_binding?: unknown;
}

/** POST to create a new session (or separate execution session) with idempotency key. */
export async function postCreateSession({
  separate,
  idempotencyKey,
  payload,
}: {
  separate: boolean;
  idempotencyKey: string;
  payload: CreateSessionRequestPayload;
}): Promise<CreateSessionResponse> {
  const send = (receiptOnly: boolean) =>
    apiFetch(separate && !("agent_id" in payload) ? "/api/execution-sessions" : "/api/sessions", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "idempotency-key": idempotencyKey,
        ...(receiptOnly ? { "matrix-receipt-only": "1" } : {}),
      },
      body: JSON.stringify({
        ...payload,
        folder_id: payload.folder_id || undefined,
        origin: "web",
      }),
    });
  const checked = "agent_revision" in payload && payload.agent_revision !== undefined;
  let response: Response;
  try {
    response = await send(false);
  } catch (error) {
    if (!checked || !(error instanceof TypeError)) throw error;
    response = await send(true);
  }
  if (!response.ok) {
    const detail = (await apiFetchText(response)).trim();
    if (response.status === 409 && detail.includes("placement_changed"))
      throw new Error("Placement changed. Check both Machines and submit again.");
    throw new Error(detail || `Session creation failed (${response.status})`);
  }
  const data = (await apiFetchJson(response)) as Partial<CreateSessionResponse>;
  if (!data.session_id) throw new Error("Session creation returned no id");
  return data as CreateSessionResponse;
}

/** Why Create failed, in place. Creating a session is live-only
 *  (docs/offline-first-sync.md, class C): a network failure says so instead
 *  of surfacing the browser's "Failed to fetch". */
export function createSessionFailureMessage(error: unknown): string {
  const unreachable = error instanceof TypeError || globalThis.navigator?.onLine === false;
  if (unreachable) {
    return "Needs a connection. A new session prepares its workspace on the Machine, so try again when Matrix is reachable.";
  }
  return error instanceof Error ? error.message : "Session creation failed";
}

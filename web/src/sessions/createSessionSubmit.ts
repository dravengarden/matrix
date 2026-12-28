import { creationOwner, pendingKey, remember } from "./pendingCreation";
import { productSessionSignal } from "../productSessionEnd";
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
  mode?: string;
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

export class PendingCreation extends Error {}
/** POST to create a new session (or separate execution session) with idempotency key. */
export async function postCreateSession({
  separate,
  idempotencyKey,
  payload,
}: {
  separate: boolean;
  idempotencyKey: string;
  payload?: CreateSessionRequestPayload;
}): Promise<CreateSessionResponse> {
  const checked = payload && "agent_revision" in payload && payload.agent_revision !== undefined;
  const owner = creationOwner();
  const pending = pendingKey(owner);
  if (!payload && !pending) throw new Error("No pending creation");
  const operation = pending ?? idempotencyKey;
  const signal = productSessionSignal();
  const send = (receiptOnly: boolean) =>
    apiFetch(
      !pending && separate && payload && !("agent_id" in payload)
        ? "/api/execution-sessions"
        : "/api/sessions",
      {
        method: "POST",
        signal,
        headers: {
          "content-type": "application/json",
          "idempotency-key": operation,
          ...(checked || pending ? { "matrix-creation-receipt": "1" } : {}),
          ...(receiptOnly ? { "matrix-receipt-only": "1" } : {}),
        },
        // An older Controller that ignores receipt headers must reject this read.
        body:
          receiptOnly || !payload
            ? ""
            : JSON.stringify({
                ...payload,
                folder_id: payload.folder_id || undefined,
                origin: "web",
              }),
      },
    );
  if (checked && !pending) remember(owner, operation);
  let read = Boolean(pending);
  for (;;) {
    let response: Response | undefined;
    let detail = "";
    try {
      response = await send(read);
      if (response.ok && response.status !== 202) {
        const data = await apiFetchJson<Partial<CreateSessionResponse>>(response);
        if (typeof data.session_id !== "string" || !data.session_id)
          throw new Error("Session creation returned no id");
        signal.throwIfAborted();
        if (checked || pending) remember(owner);
        if (operation !== idempotencyKey)
          throw new RecoveredCreation("Previous creation completed. Open Sessions to view it.");
        return data as CreateSessionResponse;
      }
      if (
        !response.ok &&
        ((!checked && !pending) || (response.status < 500 && response.status !== 408)) &&
        (!read || response.headers.has("matrix-creation-final"))
      ) {
        detail =
          (await apiFetchText(response)).trim() ||
          "Session creation failed (" + response.status + ")";
      }
    } catch (error) {
      if (error instanceof RecoveredCreation || (!checked && !pending)) throw error;
      signal.throwIfAborted();
    }
    if (detail) {
      if (checked || pending) remember(owner);
      if (response?.status === 409 && detail.includes("placement_changed"))
        throw new Error("Placement changed. Check both Machines and submit again.");
      throw new Error(detail);
    }
    if (!checked && !pending) throw new Error("Session creation failed");
    if (read)
      throw new PendingCreation(
        "Creation outcome pending. Submit again to check the same operation.",
      );
    read = true;
  }
}
class RecoveredCreation extends Error {}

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

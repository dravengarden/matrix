import {
  prepareCardeaPasskeyRequestOptions,
  serializeCardeaPasskeyAssertion,
  type SerializedCardeaPasskeyRequestOptions,
} from "../auth/cardeaPasskey";
import { apiFetch, apiFetchJson, apiFetchText } from "./httpClient";
import { productSessionSignal } from "../productSessionEnd";

export interface AgentBinding {
  agent_switch_admissible?: boolean;
  agent_id?: string | null;
  agent_revision?: number | null;
  agent_changed?: boolean;
}
export interface AgentDraft {
  name: string;
  runtime: string;
  backend: string;
  account_id: string;
  model: string | null;
  effort: string | null;
  allow_session_override: boolean;
}
export type ReplacementSelection = Record<"folders" | "routes" | "automations", string[]>;
export interface ReplacementPreview {
  slug: string;
  preview: string;
  compatible: boolean;
  adopt?: {
    id: string;
    name: string;
    revision: number;
    model: string | null;
    effort: string | null;
  } | null;
  inputs: Record<keyof ReplacementSelection | "aliases", Record<string, number | string>>;
}
export interface Agent extends AgentDraft {
  slug?: string | null;
  alias_of?: string | null;
  id: string;
  revision: number;
  account_label: string | null;
  preset?: string | null;
  variant_of?: string | null;
  runtime_machine_pin?: string | null;
  archived: boolean;
  usable: boolean;
  unusable_reason?: string;
  /** False when the Agent's Account is owner-started only (`agent_initiated_use = deny`). */
  agent_initiated?: boolean;
  automation_model_note?: string;
  staged_automation_revisions?: string[];
}
export interface AgentOptions {
  runtimes: string[];
  backends: {
    runtime: string;
    backend: string;
    accounts: { id: string; label: string }[];
    models: { model: string; efforts: string[] }[];
  }[];
}
interface OptionResponse {
  runtimes: {
    id: string;
    backends: {
      id: string;
      accounts: { id: string; label: string }[];
      choices: { model: string | null; effort: string | null }[];
    }[];
  }[];
}
export function agentOptions(data: OptionResponse): AgentOptions {
  return {
    runtimes: data.runtimes.map((r) => r.id),
    backends: data.runtimes.flatMap((r) =>
      r.backends.map((b) => {
        const models = new Map<string, Set<string>>([["", new Set([""])]]);
        for (const { model, effort } of b.choices) {
          const key = model ?? "";
          const efforts = models.get(key) ?? new Set<string>();
          efforts.add(effort ?? "");
          models.set(key, efforts);
        }
        return {
          runtime: r.id,
          backend: b.id,
          accounts: b.accounts,
          models: Array.from(models, ([model, efforts]) => ({ model, efforts: [...efforts] })),
        };
      }),
    ),
  };
}
export interface MigrationReport {
  unresolved: unknown[];
}
export interface AgentSelection {
  agent_revision?: number;
  agent_id: string;
  overrides?: { model?: string; effort?: string };
}

const path = (id: string) => "/api/agents/" + encodeURIComponent(id);
async function request<T>(url: string, method = "GET", body?: unknown): Promise<T> {
  const response = await apiFetch(url, {
    method,
    signal: productSessionSignal(),
    ...(body
      ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }
      : {}),
  });
  if (!response.ok)
    throw new Error((await apiFetchText(response)).trim() || `Request failed (${response.status})`);
  return response.status === 204 ? (undefined as T) : apiFetchJson<T>(response);
}
type Challenge = { challenge: string; publicKey: SerializedCardeaPasskeyRequestOptions };
async function confirmEdit<T extends object>(
  send: (step: unknown) => Promise<T | Challenge>,
): Promise<T> {
  const plan = await send({ action: "begin" });
  if (!("publicKey" in plan)) return plan;
  const credential = await navigator.credentials.get({
    publicKey: prepareCardeaPasskeyRequestOptions(plan.publicKey),
  });
  if (!(credential instanceof PublicKeyCredential)) throw new Error("Confirmation cancelled");
  const result = await send({
    action: "confirm",
    challenge: plan.challenge,
    assertion: serializeCardeaPasskeyAssertion(credential),
  });
  if ("publicKey" in result) throw new Error("Confirmation expired");
  return result;
}
export class AgentAccessDenied extends Error {}
export const agentsApi = {
  async list(): Promise<Agent[] | null> {
    const response = await apiFetch("/api/agents", {
      expectedStatuses: [404],
      signal: productSessionSignal(),
    });
    if (response.status === 404) return null;
    if (response.status === 401 || response.status === 403)
      throw new AgentAccessDenied("Agent access denied");
    if (!response.ok) throw new Error(`Could not load Agents (${response.status})`);
    const { agents } = await apiFetchJson<{ agents: Agent[] }>(response);
    if (!Array.isArray(agents)) throw new Error("Invalid Agent list");
    return agents;
  },
  session: (id: string) => request<AgentBinding>(`/api/sessions/${encodeURIComponent(id)}/info`),
  get: (id: string) => request<Agent>(path(id)),
  options: () => request<OptionResponse>("/api/agents/options").then(agentOptions),
  report: () => request<MigrationReport>("/api/agents/migration-report"),
  create: (draft: AgentDraft) => request<Agent>("/api/agents", "POST", draft),
  edit: (agent: Agent, draft: AgentDraft) =>
    confirmEdit<Agent>((step_up) =>
      request<Agent | Challenge>(path(agent.id), "PATCH", {
        ...draft,
        expected_revision: agent.revision,
        step_up,
      }),
    ),
  previewReplacement: (agent: Agent, draft: AgentDraft, operation_id: string) =>
    request<ReplacementPreview>(path(agent.id) + "/replace", "POST", {
      draft,
      operation_id,
      expected_revision: agent.revision,
    }),
  async replace(
    agent: Agent,
    draft: AgentDraft,
    operation_id: string,
    preview: string,
    selected: ReplacementSelection,
  ) {
    const send = (step_up: unknown) =>
      request<
        | { staged_automation_revisions: string[] }
        | { challenge: string; publicKey: SerializedCardeaPasskeyRequestOptions }
      >(path(agent.id) + "/replace", "POST", {
        draft,
        operation_id,
        expected_revision: agent.revision,
        preview,
        selected,
        step_up,
      });
    return confirmEdit<{ staged_automation_revisions: string[] }>(send);
  },
  slug: (agent: Agent, slug?: string) =>
    request<{ slug: string }>(path(agent.id) + "/slug", "POST", {
      expected_revision: agent.revision,
      slug,
    }),
  duplicate: (id: string, name: string) =>
    request<Agent>(path(id) + "/duplicate", "POST", { name }),
  archive: (agent: Agent) =>
    request<Agent>(path(agent.id) + "/archive", "POST", { expected_revision: agent.revision }),
  switchNext: (id: string, agent_id: string) =>
    request<void>(`/api/sessions/${encodeURIComponent(id)}/switch-agent`, "POST", { agent_id }),
  stage: (
    id: string,
    body: { operation_id: string; files: Record<string, string>; agent_id: string },
  ) =>
    request<{ revision_seq: number }>(
      `/api/automations/${encodeURIComponent(id)}/stage`,
      "POST",
      body,
    ),
};

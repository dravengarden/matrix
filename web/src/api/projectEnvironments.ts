import { confirmEdit, type StepUpChallenge } from "../auth/cardeaStepUp";
import { productSessionSignal } from "../productSessionEnd";
import { apiFetch, apiFetchJson, apiFetchText } from "./httpClient";

const ROOT = "/api/admission/profiles";
const KIND = "project_environment";

/** The stored request. A field left out means its default. */
export interface EnvironmentFields {
  project: string;
  profile?: string;
  toolchain?: string;
  resources?: { memory_mib?: number; cpu_weight?: number; tasks_max?: number };
  env?: Record<string, string>;
}
export interface EnvironmentDocument {
  slug: string;
  revision: number;
  payload: EnvironmentFields;
  archived: boolean;
}
type PlanChallenge = StepUpChallenge & { base: number; plan_digest: string };
type Committed = { status: string; profile: EnvironmentDocument };

const path = (slug: string) => `${ROOT}/${KIND}/${encodeURIComponent(slug)}`;

async function failure(response: Response): Promise<Error> {
  const text = (await apiFetchText(response)).trim();
  try {
    const { error } = JSON.parse(text) as { error?: { message?: string } };
    if (error?.message) return new Error(error.message);
  } catch (cause) {
    return new Error(text || `Request failed (${response.status})`, { cause });
  }
  return new Error(`Request failed (${response.status})`);
}
async function request<T>(url: string, method = "GET", body?: unknown): Promise<T> {
  const response = await apiFetch(url, {
    method,
    signal: productSessionSignal(),
    ...(body
      ? { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }
      : {}),
  });
  if (!response.ok) throw await failure(response);
  return apiFetchJson<T>(response);
}

/** The proof covers exactly the plan that the server described in its challenge. */
const bound = (challenge: PlanChallenge | undefined) =>
  challenge ? { base: challenge.base, plan_digest: challenge.plan_digest } : {};

export const projectEnvironmentsApi = {
  list: async (): Promise<EnvironmentDocument[]> =>
    (await request<{ profiles: EnvironmentDocument[] }>(`${ROOT}?kind=${KIND}`)).profiles,
  /** The current document, also when it was removed; `null` when none ever existed. */
  async get(slug: string): Promise<EnvironmentDocument | null> {
    const response = await apiFetch(path(slug), {
      expectedStatuses: [404],
      signal: productSessionSignal(),
    });
    if (response.status === 404) return null;
    if (!response.ok) throw await failure(response);
    return (await apiFetchJson<{ profile: EnvironmentDocument }>(response)).profile;
  },
  save: (
    slug: string,
    expected_revision: number,
    fields: EnvironmentFields,
    operation_id: string,
  ): Promise<Committed> =>
    confirmEdit<Committed, PlanChallenge>((step_up, challenge) =>
      request(path(slug), "PUT", {
        expected_revision,
        operation_id,
        fields,
        step_up,
        ...bound(challenge),
      }),
    ),
  remove: (document: EnvironmentDocument, operation_id: string): Promise<Committed> =>
    confirmEdit<Committed, PlanChallenge>((step_up, challenge) =>
      request(`${path(document.slug)}/archive`, "POST", {
        expected_revision: document.revision,
        operation_id,
        step_up,
        ...bound(challenge),
      }),
    ),
};

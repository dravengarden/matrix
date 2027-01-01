import { apiFetch, apiFetchJson } from "./api/httpClient";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { providerDisplayName } from "./providerDisplayName";

/** Agent tools the Controller enforces: per agent kind, per-session overrides. */
export interface CallTarget {
  agent: string;
  preset?: string;
  /** A custom choice instead of a preset: values for the option ids presets
   * set (model, reasoning). Never together with `preset`. */
  options?: Record<string, string>;
}

/** What a target's calls run with: a preset, custom values, or neither. */
export type TargetChoice = Pick<CallTarget, "preset" | "options">;

export interface CallsPolicy {
  review?: ReviewPreferences;
  enabled: boolean;
  targets: CallTarget[];
  default: string;
  max_concurrent: number;
  /** Calls one owner turn may admit; a turn starts at the owner's latest prompt. */
  max_per_turn: number;
  /** Image calls may run at all. Absent from older Controllers. */
  images?: boolean;
  /** Image calls may also use the caller's own family. */
  self_images?: boolean;
  /** False only when a person switched the caller's own family off. */
  self_calls?: boolean;
}

/** Effort order inside a family for reviews not declared high risk. */
export type ReviewEffort = "max" | "standard";
export interface ReviewPreferences {
  claude: string[];
  gpt: string[];
  /** Absent from older Controllers, which always try Max first. */
  claude_effort?: ReviewEffort;
  gpt_effort?: ReviewEffort;
}
export const DEFAULT_REVIEW_PREFERENCES: ReviewPreferences = {
  claude: ["opus", "fable"],
  gpt: ["sol", "astra"],
  claude_effort: "max",
  gpt_effort: "max",
};

export interface AgentTools {
  schema: 1;
  /** Served by the runtime Machine's installed memory backend Plugin. */
  memory: { tools: boolean; recall: boolean };
  calls: CallsPolicy;
}

export interface MemoryConfigured {
  tools: boolean;
  recall: boolean;
}

export interface SessionToolsOverride {
  schema: 1;
  memory?: { tools?: boolean; recall?: boolean };
  calls?: {
    enabled?: boolean;
    targets?: CallTarget[];
    default?: string;
    /** This session's calls per owner turn; only the owner may raise it. */
    max_per_turn?: number;
    review?: Partial<ReviewPreferences>;
    images?: boolean;
    self_images?: boolean;
    self_calls?: boolean;
  };
}

export interface ToolPreset {
  id: string;
  name: string;
  detail: string;
  is_default: boolean;
  values?: Record<string, string>;
}

/** One finer setting a target's presets set, with its choices. */
export interface ToolOption {
  id: string;
  name: string;
  choices: { value: string; name: string }[];
}

/** One reviewer in the routing table: a family, optional exact model and efforts. */
export interface RoutingRow {
  family: string;
  model?: string;
  efforts?: string[];
}
export interface QuotaAmpleTier {
  min_remaining_percent: number;
  comfort_remaining_percent: number;
  auto: RoutingRow[];
}
export interface RoutingTier {
  auto: RoutingRow[];
  allow?: RoutingRow[];
  quota_ample?: QuotaAmpleTier;
}
/** Pilot medians at the top level (null when unmeasured), field medians apart. */
export interface RoutingCost {
  median_tokens: number | null;
  n?: number;
  serious_recall?: string;
  field?: { purpose: string; median_tokens: number; median_minutes: number; n: number };
}
/** docs/review-routing.md; read-only. Absent from older Controllers. */
export interface AnalysisRouting {
  auto: RoutingRow[];
  context_ask?: RoutingRow[];
}
export interface ReviewRouting {
  evidence: string;
  providers: Record<
    string,
    {
      high?: RoutingTier;
      routine?: RoutingTier;
      economy?: RoutingTier;
      analysis?: AnalysisRouting;
    }
  >;
  costs: Record<string, RoutingCost>;
}

export interface ToolsCatalog {
  call_targets: {
    agent: string;
    presets: ToolPreset[];
    options?: ToolOption[];
  }[];
  review_routing?: ReviewRouting;
}

/** The values a choice sets: its preset's, or its custom ones. */
export function choiceValues(
  choice: TargetChoice | undefined,
  presets: readonly ToolPreset[],
): Record<string, string> {
  if (choice?.options) return { ...choice.options };
  const preset = presets.find((candidate) => candidate.id === choice?.preset);
  return { ...preset?.values };
}

/** A choice from values: the preset that sets exactly them, else custom. */
export function choiceFor(
  values: Record<string, string>,
  presets: readonly ToolPreset[],
): TargetChoice {
  const keys = Object.keys(values).sort();
  if (keys.length === 0) return {};
  const same = presets.find((preset) => {
    const own = preset.values ?? {};
    const ownKeys = Object.keys(own).sort();
    return (
      ownKeys.length === keys.length &&
      ownKeys.every((key, index) => key === keys[index] && own[key] === values[key])
    );
  });
  return same ? { preset: same.id } : { options: values };
}

export interface SessionToolsView {
  session_id: string;
  agent: string;
  defaults: AgentTools;
  defaults_customized: boolean;
  override: SessionToolsOverride;
  effective: AgentTools;
  catalog: ToolsCatalog;
}

export interface PolicySource {
  head?: { revision: number; concurrency: number | null } | null;
  id: string;
  revision: number;
  concurrency: number | null;
  tool_count: number | null;
  shared?: boolean;
  consumers?: string[];
  affected_agents: { id: string; name: string; revision: number; effective_concurrency?: number }[];
}

export interface AgentToolsList {
  profiles?: PolicySource[];
  agents: {
    agent: string;
    settings: AgentTools;
    customized: boolean;
    /** Memory switches that come from the service configuration. */
    memory_configured?: MemoryConfigured;
    profiles?: PolicySource[] | null;
  }[];
  catalog: ToolsCatalog;
}

export const AUTO = "auto";
export const CONCURRENCY_CHOICES = [1, 2, 3, 4, 8] as const;
export const TURN_LIMIT_CHOICES = [4, 8, 16, 32, 64, 128] as const;

export function agentLabel(agent: string): string {
  if (agent === "codex") return "Codex";
  if (agent === "claude-code") return "Claude";
  if (agent === AUTO) return "Auto";
  const named = providerDisplayName(agent);
  if (named) return named;
  return agent
    .split("-")
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

/** Agents of one family review alike: a call within it is a call to oneself
 * (mirrors `same_family` in components/server/src/server/agent_tools.rs). */
export function sameFamily(left: string, right: string): boolean {
  const family = (agent: string): string =>
    ["claude", "codex"].find((name) => agent === name || agent.startsWith(`${name}-`)) ?? agent;
  return family(left) === family(right);
}

/** The catalog targets in the order Auto prefers: `caller`'s own family last. */
export function callableTargets(
  caller: string,
  catalog: ToolsCatalog,
): ToolsCatalog["call_targets"] {
  const own = (target: { agent: string }): number => Number(sameFamily(target.agent, caller));
  return catalog.call_targets.toSorted((left, right) => own(left) - own(right));
}

/** Allow or refuse one agent. Refusing the caller's own family is recorded
 * apart from the list: older settings never name it, though it is allowed. */
export function allowTarget(
  calls: CallsPolicy,
  caller: string,
  agent: string,
  allowed: boolean,
  choice?: TargetChoice,
): Pick<CallsPolicy, "targets" | "self_calls"> {
  const targets = withTarget(calls.targets, agent, allowed, choice);
  return sameFamily(agent, caller) ? { targets, self_calls: allowed } : { targets };
}

/** Replace, add or remove one agent from a target list, keeping its order. */
export function withTarget(
  targets: CallTarget[],
  agent: string,
  allowed: boolean,
  choice?: string | TargetChoice,
): CallTarget[] {
  const existing = targets.find((target) => target.agent === agent);
  if (!allowed) return targets.filter((target) => target.agent !== agent);
  const picked: TargetChoice = typeof choice === "string" ? { preset: choice } : (choice ?? {});
  const next: CallTarget =
    picked.preset !== undefined
      ? { agent, preset: picked.preset }
      : picked.options && Object.keys(picked.options).length > 0
        ? { agent, options: picked.options }
        : { agent };
  return existing
    ? targets.map((target) => (target.agent === agent ? next : target))
    : [...targets, next];
}

/** Keep a default that still names an allowed agent. */
export function normalizedDefault(policy: CallsPolicy): string {
  return policy.default === AUTO || policy.targets.some((target) => target.agent === policy.default)
    ? policy.default
    : AUTO;
}

function sameTargets(left: CallTarget[], right: CallTarget[]): boolean {
  const key = (target: CallTarget): unknown[] => [
    target.agent,
    target.preset,
    target.options
      ? Object.entries(target.options).sort(([a], [b]) => a.localeCompare(b))
      : undefined,
  ];
  return JSON.stringify(left.map(key)) === JSON.stringify(right.map(key));
}

/** The minimal session override producing `next` over the agent defaults:
 * fields equal to the defaults are inherited, not copied. */
export function overrideFor(defaults: AgentTools, next: AgentTools): SessionToolsOverride {
  const override: SessionToolsOverride = { schema: 1 };
  const memory: NonNullable<SessionToolsOverride["memory"]> = {};
  if (next.memory.tools !== defaults.memory.tools) {
    memory.tools = next.memory.tools;
  }
  if (next.memory.recall !== defaults.memory.recall) {
    memory.recall = next.memory.recall;
  }
  if (Object.keys(memory).length > 0) override.memory = memory;
  const calls: NonNullable<SessionToolsOverride["calls"]> = {};
  const review: Partial<ReviewPreferences> = {};
  for (const family of ["claude", "gpt"] as const) {
    const order = (next.calls.review ?? DEFAULT_REVIEW_PREFERENCES)[family];
    if (
      JSON.stringify(order) !==
      JSON.stringify((defaults.calls.review ?? DEFAULT_REVIEW_PREFERENCES)[family])
    ) {
      review[family] = order;
    }
  }
  for (const key of ["claude_effort", "gpt_effort"] as const) {
    const effort = (next.calls.review ?? DEFAULT_REVIEW_PREFERENCES)[key] ?? "max";
    if (effort !== ((defaults.calls.review ?? DEFAULT_REVIEW_PREFERENCES)[key] ?? "max")) {
      review[key] = effort;
    }
  }
  if (Object.keys(review).length > 0) calls.review = review;
  if (next.calls.enabled !== defaults.calls.enabled) {
    calls.enabled = next.calls.enabled;
  }
  if (!sameTargets(next.calls.targets, defaults.calls.targets)) {
    calls.targets = next.calls.targets;
  }
  if (normalizedDefault(next.calls) !== normalizedDefault(defaults.calls)) {
    calls.default = normalizedDefault(next.calls);
  }
  if (next.calls.max_per_turn !== defaults.calls.max_per_turn) {
    calls.max_per_turn = next.calls.max_per_turn;
  }
  if ((next.calls.images ?? true) !== (defaults.calls.images ?? true)) {
    calls.images = next.calls.images ?? true;
  }
  if ((next.calls.self_images ?? false) !== (defaults.calls.self_images ?? false)) {
    calls.self_images = next.calls.self_images ?? false;
  }
  if ((next.calls.self_calls ?? true) !== (defaults.calls.self_calls ?? true)) {
    calls.self_calls = next.calls.self_calls ?? true;
  }
  if (Object.keys(calls).length > 0) override.calls = calls;
  return override;
}

export function overridden(override: SessionToolsOverride): boolean {
  return override.memory !== undefined || override.calls !== undefined;
}

async function json<T>(response: Response, what: string): Promise<T> {
  if (!response.ok) throw new Error(`${what} (${response.status})`);
  return (await apiFetchJson(response)) as T;
}

export async function fetchSessionTools(session: string): Promise<SessionToolsView> {
  return await json(
    await apiFetch(`/api/sessions/${encodeURIComponent(session)}/tools`),
    "Tools unavailable",
  );
}

// A start page and its settings sheet can display the same session together.
// Fan out acknowledged writes; never retain a second copy of the document.
const sessionToolsListeners = new Map<string, Set<(value: SessionToolsView) => void>>();
const sessionToolsWrites = new Set<string>();
const sessionToolsWriteListeners = new Set<() => void>();
const subscribeToolsWrites = (receive: () => void): (() => void) => {
  sessionToolsWriteListeners.add(receive);
  return () => {
    sessionToolsWriteListeners.delete(receive);
  };
};
const notifyToolsWrites = (): void => {
  for (const receive of sessionToolsWriteListeners) receive();
};

export function useSessionToolsSaving(session: string): boolean {
  return useSyncExternalStore(
    subscribeToolsWrites,
    () => sessionToolsWrites.has(session),
    () => false,
  );
}

export function subscribeSessionTools(
  session: string,
  receive: (value: SessionToolsView) => void,
): () => void {
  const listeners = sessionToolsListeners.get(session) ?? new Set();
  listeners.add(receive);
  sessionToolsListeners.set(session, listeners);
  return () => {
    listeners.delete(receive);
    if (listeners.size === 0) sessionToolsListeners.delete(session);
  };
}

export async function saveSessionTools(
  session: string,
  override: SessionToolsOverride,
): Promise<SessionToolsView> {
  // Admission is synchronous, including two presses before React has painted
  // disabled controls. Only one whole-document write per session may be in flight.
  if (sessionToolsWrites.has(session)) {
    throw new Error("Tools are already being saved. Try again when the save finishes.");
  }
  sessionToolsWrites.add(session);
  notifyToolsWrites();
  try {
    const saved = await json<SessionToolsView>(
      await apiFetch(`/api/sessions/${encodeURIComponent(session)}/tools`, {
        method: "PUT",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(override),
      }),
      "Tools were not saved",
    );
    for (const receive of sessionToolsListeners.get(session) ?? []) {
      receive(saved);
    }
    return saved;
  } finally {
    sessionToolsWrites.delete(session);
    notifyToolsWrites();
  }
}

export async function fetchAgentTools(): Promise<AgentToolsList> {
  return await json(await apiFetch("/api/agent-tools"), "Agent tools unavailable");
}

export async function adoptProfile(
  agent: PolicySource["affected_agents"][number],
  profile: PolicySource,
): Promise<AgentToolsList> {
  await json(
    await apiFetch(`/api/agents/${encodeURIComponent(agent.id)}/resources`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        expected_revision: agent.revision,
        profile: { id: profile.id, revision: profile.revision, constraints: null },
      }),
    }),
    "Could not adopt this revision. Reload and check the Agent's restrictions.",
  );
  return fetchAgentTools();
}

export async function saveAgentTools(
  agent: string,
  settings: AgentTools | null,
): Promise<{
  agent: string;
  settings: AgentTools;
  customized: boolean;
  memory_configured?: MemoryConfigured;
}> {
  return await json(
    await apiFetch(`/api/agent-tools/${encodeURIComponent(agent)}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ settings }),
    }),
    "Defaults were not saved",
  );
}

/** Load-and-save state for one remote document; edits apply optimistically
 * and the server's answer replaces them. */
export function useRemoteDocument<T>(
  load: () => Promise<T>,
  key: string,
  subscribe?: (receive: (value: T) => void) => () => void,
): {
  value: T | null;
  error: string | null;
  saving: boolean;
  save: (write: () => Promise<T>, optimistic?: T) => void;
} {
  const [value, setValue] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const acknowledgedRevision = useRef(0);
  useEffect(() => {
    let live = true;
    let received = false;
    setValue(null);
    setError(null);
    const unsubscribe = subscribe?.((saved) => {
      received = true;
      acknowledgedRevision.current += 1;
      if (live) {
        setValue(saved);
        setError(null);
      }
    });
    load().then(
      (loaded) => live && !received && setValue(loaded),
      (failure: unknown) =>
        live && !received && setError(String((failure as Error).message ?? failure)),
    );
    return () => {
      live = false;
      unsubscribe?.();
    };
    // `key` names the document; `load` and `subscribe` close over that identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  const save = useCallback(
    (write: () => Promise<T>, optimistic?: T) => {
      const previous = value;
      const revision = acknowledgedRevision.current;
      if (optimistic !== undefined) setValue(optimistic);
      setSaving(true);
      write()
        .then(
          (saved) => {
            setValue(saved);
            setError(null);
          },
          (failure: unknown) => {
            if (acknowledgedRevision.current === revision) setValue(previous);
            setError(String((failure as Error).message ?? failure));
          },
        )
        .finally(() => setSaving(false));
    },
    [value],
  );
  return { value, error, saving, save };
}

export async function narrowProfile(
  profile: PolicySource,
  concurrency: number,
): Promise<AgentToolsList> {
  await json(
    await apiFetch(`/api/policy-profiles/${encodeURIComponent(profile.id)}/revisions`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        expected_revision: profile.revision,
        concurrency,
        private_agent:
          profile.shared === false && profile.affected_agents.length === 1
            ? { id: profile.affected_agents[0]?.id, revision: profile.affected_agents[0]?.revision }
            : undefined,
      }),
    }),
    "Could not save this profile revision. Reload and check its current limit.",
  );
  return fetchAgentTools();
}

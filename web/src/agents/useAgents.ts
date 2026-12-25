import type { AgentBinding } from "../api/agents";
import type { ConfigOption, SessionMeta } from "../protocol";
import { useEffect, useState } from "react";
import {
  AgentAccessDenied,
  agentsApi,
  type Agent,
  type AgentOptions,
  type AgentSelection,
} from "../api/agents";

import { jsonValueEqual } from "../sessionIdentity";
import { useSettledState } from "../settledState";
import { productSyncPrincipal } from "../productSyncIdentity";
import { productSessionSignal } from "../productSessionEnd";
let reading: { owner: string; request: Promise<Agent[] | null> } | undefined;
function loadAgents(owner: string) {
  if (reading?.owner !== owner) {
    const current = agentsApi.list().finally(() => {
      if (reading?.request === current) reading = undefined;
    });
    reading = { owner, request: current };
  }
  return reading.request;
}
const changed = "cowboy:agents-updated";
export function refreshAgents() {
  reading = undefined;
  globalThis.dispatchEvent(new Event(changed));
}
export { agentsApi };
// Only for display. A form must choose from a list it loaded itself.
let lastList: { owner: string; agents: Agent[] | null } | undefined;
/** `remembered` starts from the last list this page loaded instead of none. */
export function useAgents(enabled = true, remembered = false) {
  const owner = productSyncPrincipal() ?? "";
  const [catalog, setCatalog] = useSettledState<typeof lastList>(() =>
    enabled && remembered && !productSessionSignal().aborted ? lastList : undefined,
  );
  const [error, setError] = useSettledState("");
  useEffect(() => {
    if (!enabled) {
      setCatalog(undefined);
      setError("");
      return;
    }
    const lifetime = productSessionSignal();
    let ticket = 0;
    const clear = () => {
      ticket++;
      lastList = undefined;
      setCatalog(undefined);
    };
    lifetime.addEventListener("abort", clear);
    function reload() {
      const mine = ++ticket;
      if (lifetime.aborted) return;
      void loadAgents(owner).then(
        (list) => {
          if (ticket === mine) {
            const next = { owner, agents: list };
            if (!jsonValueEqual(lastList, next)) lastList = next;
            setCatalog(lastList);
            setError("");
          }
        },
        (err) => {
          if (ticket === mine) {
            setError(String(err));
            if (err instanceof AgentAccessDenied) {
              lastList = undefined;
              setCatalog(undefined);
            }
          }
        },
      );
    }
    reload();
    globalThis.addEventListener(changed, reload);
    globalThis.addEventListener("focus", reload);
    return () => {
      ticket++;
      lifetime.removeEventListener("abort", clear);
      globalThis.removeEventListener(changed, reload);
      globalThis.removeEventListener("focus", reload);
    };
  }, [enabled, owner]);
  return { agents: enabled && owner === catalog?.owner ? catalog.agents : undefined, error };
}
// Placement uses legacy provider IDs until Machine inventory is backend-aware.
// Keep aligned with components/provider-sdk/src/backend.rs::legacy_backend.
export function agentProvider(agent: Agent) {
  const providers: Record<string, string> = {
    "claude-code.deepseek": "claude-deepseek",
    "codex.deepseek": "codex-deepseek",
    "matrix-pi.openai": "matrix-pi-openai",
    "matrix-pi.anthropic": "matrix-pi-anthropic",
    "matrix-pi.deepseek": "matrix-pi-deepseek",
    "matrix-pi.google": "matrix-pi-gemini",
  };
  return providers[agent.backend] ?? agent.runtime;
}
// Session metadata on older streams omits the HTTP-only binding snapshot.
export function useSessionAgent(
  session: SessionMeta | undefined,
  agents: Agent[] | null | undefined,
) {
  const [info, setInfo] = useState<{ id: string; binding: AgentBinding }>();
  useEffect(() => {
    if (!session || !agents?.length || session.system || session.agent_changed !== undefined)
      return;
    let active = true;
    void agentsApi.session(session.id).then(
      (binding) => {
        if (active) setInfo({ id: session.id, binding });
      },
      () => {
        if (active) setInfo(undefined);
      },
    );
    return () => {
      active = false;
    };
  }, [agents, session?.id, session?.system, session?.agent_changed]);
  return session && session.agent_changed === undefined && info?.id === session.id
    ? info.binding
    : session;
}
export function selectable(a: Agent) {
  return !a.archived && a.usable;
}
// A new session without a directory default starts here. The catalog is sorted
// by name, so its first entry is an accident of spelling, not a preference.
const DEFAULT_AGENT_PRESET = "claude-code/opus-default";
export function initialAgentId(
  agents: readonly Agent[],
  preferred?: string | null,
  binding?: string | null,
  session?: Pick<SessionMeta, "provider" | "provider_account_id">,
  options?: readonly ConfigOption[],
  preset?: string | null,
) {
  const usable = agents
    .filter(selectable)
    .sort((a, b) => Number(Boolean(a.variant_of)) - Number(Boolean(b.variant_of)));
  const explicit = usable.find((a) => a.id === preferred);
  if (explicit) return explicit.id;
  if (preferred) return preferred;
  const bound = usable.find((a) => a.id === binding);
  // A historical variant must pass equivalentVariant before live options
  // can influence the choice. A different Agent may match the same model.
  if (session && binding && (!bound || bound.variant_of)) return binding;
  if (session) {
    const same = usable.filter(
      (a) =>
        agentProvider(a) === session.provider &&
        (!session.provider_account_id || a.account_id === session.provider_account_id),
    );
    const value = (...keys: string[]) => options?.find((o) => keys.includes(o.id))?.currentValue;
    const model = value("model");
    const effort = value("reasoning_effort", "effort", "thought_level");
    const exact = same.filter(
      (a) => (!model || a.model === model) && (!effort || a.effort === effort),
    );
    return (
      (
        exact.find((a) => a === bound) ??
        exact[0] ??
        same.find((a) => a === bound) ??
        same[0] ??
        bound ??
        usable[0]
      )?.id ??
      preferred ??
      binding ??
      ""
    );
  }
  return (
    (
      bound ??
      (preset ? usable.find((a) => a.preset === preset) : undefined) ??
      usable.find((a) => a.preset === DEFAULT_AGENT_PRESET) ??
      usable[0]
    )?.id ??
    preferred ??
    ""
  );
}
export function agentPreselection(agents: readonly Agent[], referenceId: string) {
  const reference = agents.find((a) => a.id === referenceId);
  const agent = agents.find((a) => a.id === reference?.variant_of && selectable(a)) ?? reference;
  return { agent, reference, id: agent?.id ?? referenceId };
}

export function equivalentVariant(
  agent: Agent,
  reference: Agent,
  allow: boolean,
  models?: AgentOptions["backends"][number]["models"],
) {
  if (!reference.variant_of) return true;
  if (
    !selectable(reference) ||
    reference.variant_of !== agent.id ||
    reference.runtime !== agent.runtime ||
    reference.backend !== agent.backend ||
    reference.account_id !== agent.account_id ||
    (reference.runtime_machine_pin ?? null) !== (agent.runtime_machine_pin ?? null)
  )
    return false;
  if (reference.model === agent.model && reference.effort === agent.effort) return true;
  if (
    !allow ||
    (!reference.model && agent.model) ||
    (!reference.effort && reference.model === agent.model && agent.effort)
  )
    return false;
  return Boolean(
    models?.some(
      (m) => m.model === (reference.model ?? "") && m.efforts.includes(reference.effort ?? ""),
    ),
  );
}

export function useAgentChoice(
  enabled: boolean,
  preferred: string | null | undefined,
  scope: string,
  overrides = false,
  {
    session,
    liveOptions,
    staged,
    preset,
  }: {
    staged?: AgentSelection["overrides"] | null;
    session?: SessionMeta;
    liveOptions?: readonly ConfigOption[] | undefined;
    preset?: string | null | undefined;
  } = {},
) {
  const { agents, error } = useAgents(enabled);
  const [choice, setChoice] = useState<{
    scope: string;
    id: string;
    revision: number;
    model: string;
    effort: string;
  }>();
  const [options, setOptions] = useState<AgentOptions>();
  useEffect(() => {
    if (!enabled) setChoice(undefined);
  }, [enabled]);
  const current = choice?.scope === scope ? choice : undefined;
  const source = useSessionAgent(session, agents);
  // Capture the first valid catalog choice for this form. Inventory refresh
  // may disable it, but cannot silently change which Agent will be created.
  const [seed, remember] = useState<{ scope: string; id: string }>();
  const initial = initialAgentId(
    agents ?? [],
    preferred,
    source?.agent_id,
    session,
    liveOptions,
    preset,
  );
  useEffect(() => {
    if (!enabled) {
      remember(undefined);
      return;
    }
    if (!session && agents?.length && initial && seed?.scope !== scope)
      remember({ scope, id: initial });
  }, [enabled, session, scope, agents, initial, seed]);
  const referenceId = current?.id ?? (seed?.scope === scope ? seed.id : initial);
  const { agent, reference, id } = agentPreselection(agents ?? [], referenceId);
  const allow = Boolean(enabled && overrides && agent?.allow_session_override);
  useEffect(() => {
    if (!allow) return;
    let active = true;
    void agentsApi.options().then(
      (value) => {
        if (active) setOptions(value);
      },
      () => {
        if (active) setOptions(undefined);
      },
    );
    return () => {
      active = false;
    };
  }, [allow, agent?.revision, agent?.id]);
  const available = allow
    ? options?.backends?.find((b) => b.runtime === agent?.runtime && b.backend === agent?.backend)
        ?.models
    : undefined;
  const models = available?.filter((m) => m.model || !agent?.model);
  const picked = current?.revision === agent?.revision ? current : undefined;
  const saved = !current && preferred === referenceId ? staged : undefined;
  const modelId = picked?.model || saved?.model || reference?.model || agent?.model || "";
  const model = models?.find((m) => m.model === modelId);
  const defaultEffort =
    saved?.effort ?? (reference?.model ? reference.effort : agent?.effort) ?? "";
  const effort =
    picked?.effort && model?.efforts.includes(picked.effort)
      ? picked.effort
      : !model || model.efforts.includes(defaultEffort)
        ? defaultEffort
        : model.efforts[0];
  const customModel = modelId && modelId !== agent?.model;
  const customEffort = effort && effort !== agent?.effort;
  const invalidVariant = Boolean(
    agent && reference?.variant_of && !equivalentVariant(agent, reference, allow, available),
  );
  const selection: AgentSelection | undefined =
    agent && selectable(agent) && !agent.alias_of && !invalidVariant
      ? {
          agent_id: id,
          ...(allow && (customModel || customEffort)
            ? {
                overrides: {
                  ...(customModel ? { model: modelId } : {}),
                  ...(customEffort ? { effort } : {}),
                },
              }
            : {}),
        }
      : undefined;
  return {
    agents,
    error,
    agent,
    id: invalidVariant ? "" : id,
    invalidVariant,
    models,
    model,
    effort,
    selection,
    legacy: agents === null || agents?.length === 0,
    changed: Boolean(current),
    select: (next: string, model = "", effort = "") =>
      setChoice({
        scope,
        id: next,
        revision: agents?.find((a) => a.id === next)?.revision ?? 0,
        model,
        effort,
      }),
    reset: () => setChoice(undefined),
  };
}

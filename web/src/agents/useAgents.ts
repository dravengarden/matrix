import type { AgentBinding } from "../api/agents";
import type { SessionMeta } from "../protocol";
import { useEffect, useState } from "react";
import { agentsApi, type Agent, type AgentOptions, type AgentSelection } from "../api/agents";

let reading: Promise<Agent[] | null> | undefined;
function loadAgents() {
  if (!reading) {
    const current = agentsApi.list().finally(() => {
      if (reading === current) reading = undefined;
    });
    reading = current;
  }
  return reading;
}
const changed = "cowboy:agents-updated";
export function refreshAgents() {
  reading = undefined;
  globalThis.dispatchEvent(new Event(changed));
}
export { agentsApi };
export function useAgents(enabled = true) {
  const [agents, setAgents] = useState<Agent[] | null>();
  const [error, setError] = useState("");
  useEffect(() => {
    if (!enabled) return;
    let ticket = 0;
    function reload() {
      const mine = ++ticket;
      void loadAgents().then(
        (list) => {
          if (ticket === mine) {
            setAgents(list);
            setError("");
          }
        },
        (err) => {
          if (ticket === mine) {
            setError(String(err));
            setAgents(undefined);
          }
        },
      );
    }
    reload();
    globalThis.addEventListener(changed, reload);
    globalThis.addEventListener("focus", reload);
    return () => {
      ticket++;
      globalThis.removeEventListener(changed, reload);
      globalThis.removeEventListener("focus", reload);
    };
  }, [enabled]);
  return { agents, error };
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
export function useAgentChoice(
  enabled: boolean,
  preferred: string | null | undefined,
  scope: string,
  overrides = false,
  session?: SessionMeta,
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
  const id =
    current?.id ||
    preferred ||
    source?.agent_id ||
    (session ? "" : agents?.find(selectable)?.id) ||
    "";
  const agent = agents?.find((a) => a.id === id);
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
  const models = available?.filter(
    (m) => (m.model || !agent?.model) && (m.efforts.some(Boolean) || !agent?.effort),
  );
  const picked = current?.revision === agent?.revision ? current : undefined;
  const model = models?.find((m) => m.model === (picked?.model || agent?.model || ""));
  const defaultEffort = agent?.effort ?? "";
  const effort =
    model && picked?.effort && model.efforts.includes(picked.effort)
      ? picked.effort
      : model?.efforts.includes(defaultEffort)
        ? defaultEffort
        : model?.efforts.find(Boolean);
  const selection: AgentSelection | undefined =
    agent && selectable(agent)
      ? {
          agent_id: id,
          ...(model && (model.model !== (agent.model ?? "") || (effort && effort !== agent.effort))
            ? {
                overrides: {
                  ...(model.model !== (agent.model ?? "") ? { model: model.model } : {}),
                  ...(effort && effort !== agent.effort ? { effort } : {}),
                },
              }
            : {}),
        }
      : undefined;
  return {
    agents,
    error,
    agent,
    id,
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

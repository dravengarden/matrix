import { labelled } from "./names.ts";
import { refused } from "./notSaved.ts";
import { profileRequest } from "./profiles.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import {
  decodeAgentCatalog,
  decodeAgentPolicy,
  Refusal,
  type T_AgentCatalog,
  type T_AgentPolicy,
} from "../crates/service/preferences/contract.generated.ts";
import { agents } from "./placements.ts";
import type { Json } from "./wire.ts";

function catalog(raw: unknown): T_AgentCatalog | undefined {
  if (!record(raw) || raw["settings_agents"] !== true) return undefined;
  const data = decodeAgentCatalog(raw["agent_catalog"]);
  if (data instanceof Refusal || data.open > 3 || data.enabled !== data.open > 0) return undefined;
  const ids = data.policies.map((p) => p.provider);
  if (new Set(ids).size !== ids.length || ids.some((id) => !["codex", "antigravity", "claude-code"].includes(id)))
    return undefined;
  return data;
}

const pin = (saved: T_AgentPolicy["settings"], provider: string) =>
  provider === "codex" ? saved?.codex_preset
    : provider === "antigravity" ? saved?.antigravity_preset : saved?.claude_preset;

/** Which memory switches count from the service configuration, not from the person. */
function configured(raw: unknown, provider: string) {
  const all = record(raw) ? raw["memory_configured"] : undefined;
  const one = record(all) ? all[provider] : undefined;
  return record(one) ? { tools: one["tools"] === true, recall: one["recall"] === true } : undefined;
}

function policy(data: T_AgentCatalog, row: T_AgentPolicy, raw: unknown) {
  const saved = row.settings;
  const origin = configured(raw, row.provider);
  // An own "off" is a choice too where the configuration would say "on".
  const own = origin !== undefined
    ? (!origin.tools && row.memory_tools !== undefined) ||
      (!origin.recall && row.memory_recall !== undefined)
    : row.memory_tools === true || row.memory_recall === true;
  // Claude is called only after a person chose it, as the service decides.
  const targets = data.policies
    .filter((p) => saved === undefined ? p.provider !== "claude-code" : saved.targets.includes(p.provider))
    .map((p) => {
      const preset = pin(saved, p.provider);
      return { agent: p.provider, ...((preset != null && preset !== "") ? { preset } : {}) };
    });
  return {
    agent: row.provider,
    customized: saved !== undefined || own,
    ...(origin !== undefined ? { memory_configured: origin } : {}),
    settings: {
      schema: 1,
      memory: { tools: row.memory_tools??false, recall: row.memory_recall??false },
      calls: {
        enabled: data.enabled && (saved?.enabled ?? true),
        targets,
        self_calls: targets.some((t) => t.agent === row.provider),
        default: targets.some((t) => t.agent === saved?.preferred) ? saved?.preferred : "auto",
        max_concurrent: Math.min(data.open, saved?.concurrent ?? data.open),
        max_per_turn: saved?.per_turn ?? 8,
      },
    },
  };
}

// The gateway publishes its eligible presets separately from session options.
export function agentTools(raw: unknown): Json | undefined {
  const data = catalog(raw);
  if (data == null) return undefined;
  const routing =
    record(raw) && record(raw["automatic_review"]) ? raw["automatic_review"] : undefined;
  const presets = routing != null && record(routing["presets"]) ? routing["presets"] : {};
  return {
    agents: data.policies.map((row) => policy(data, row, raw)),
    catalog: {
      ...(routing != null && record(routing["review_routing"])
        ? { review_routing: routing["review_routing"] }
        : {}),
      call_targets: data.enabled
        ? data.policies.map((p) => ({ agent: p.provider, presets: presets[p.provider] ?? [] }))
        : [],
    },
  };
}

function change(row: T_AgentPolicy, body: unknown, offered:boolean) {
  if (!record(body) || Object.keys(body).length !== 1) return undefined;
  const settings = body["settings"];
  const base = { provider: row.provider, revision: row.revision };
  if (settings === null) return base;
  if (!record(settings) || settings["schema"] !== 1) return undefined;
  const calls = settings["calls"];
  const memory = settings["memory"];
  if (
    !record(memory) ||
    typeof memory["tools"]!=="boolean" ||
    typeof memory["recall"]!=="boolean" || (!offered && (memory["tools"]||memory["recall"])) ||
    !record(calls) ||
    !array(calls["targets"]) ||
    Object.keys(calls).some(
      (k) =>
        !["enabled", "targets", "self_calls", "default", "max_concurrent", "max_per_turn"].includes(
          k,
        ),
    )
  )
    return undefined;
  const targets = calls["targets"].map((t) =>
    record(t) && Object.keys(t).every((k) => k === "agent" || k === "preset")
      ? t["agent"]
      : undefined,
  );
  const pins: Record<string, unknown> = {};
  for (const item of calls["targets"]) {
    if (record(item) && item["preset"] !== undefined) {
      const agent = item["agent"] === "claude-code" ? "claude" : item["agent"];
      if (agent !== "codex" && agent !== "antigravity" && agent !== "claude") return undefined;
      pins[agent + "_preset"] = item["preset"];
    }
  }
  if (calls["self_calls"] !== targets.includes(row.provider)) return undefined;
  const next = decodeAgentPolicy({
    ...base,
    ...(offered?{memory_tools:memory["tools"],memory_recall:memory["recall"]}:{}),
    settings: {
      ...pins,
      enabled: calls["enabled"],
      targets,
      preferred: calls["default"],
      concurrent: calls["max_concurrent"],
      per_turn: calls["max_per_turn"],
    },
  });
  return next instanceof Refusal ? undefined : next;
}

export async function agentRequest(
  req: Request,
  path: string,
  raw: unknown,
  call: (path: string, init: RequestInit) => Promise<Response>,
  update: (next: unknown) => void,
): Promise<Response | undefined> {
  if (!record(raw)) return undefined;
  const data = catalog(raw);
  if (data == null) return undefined;
  if (path.startsWith("/api/agents")) {
    const profile = await profileRequest(req, path, raw, agents(raw), call, update);
    if (profile != null) return profile;
  }
  if (req.method === "GET") {
    if (path === "/api/agent-tools") return Response.json(agentTools(raw));
    if (path === "/api/agents/migration-report") return Response.json({ unresolved: [] });
    if (path.startsWith("/api/agents/service%3A")) {
      const agent = agents(raw).find(
        (a) => path === "/api/agents/" + encodeURIComponent(String(a["id"])),
      );
      return agent != null ? Response.json(labelled(raw, [agent])[0]) : new Response(null, { status: 404 });
    }
  }
  if (
    (req.method === "POST" || req.method === "PATCH") &&
    (path === "/api/agents" || path.startsWith("/api/agents/service%3A"))
  )
    return Response.json(
      {
        error: { message: "This service uses fixed, account-backed Agents. No changes were made." },
      },
      { status: 409 },
    );
  if (req.method !== "PUT" || !path.startsWith("/api/agent-tools/")) return undefined;
  const row = data.policies.find((p) => path === "/api/agent-tools/" + p.provider);
  if (row == null || !data.enabled)
    return Response.json({ error: "Calls are unavailable" }, { status: 403 });
  const next = change(row, await req.json().catch(() => undefined),raw["session_memory"]===true);
  if (next == null) return Response.json({ error: "Unsupported worker setting" }, { status: 422 });
  const response = await call("/v1/settings/agent-defaults", {
    method: "PUT",
    headers: { "content-type": "application/json" },
    signal: req.signal,
    body: JSON.stringify(next),
  });
  if (response.status === 409 || response.status === 428)
    return await refused("Defaults", response, { place: "defaults" });
  if (!response.ok) return response;
  const saved = decodeAgentPolicy(await response.json());
  if (
    saved instanceof Refusal ||
    saved.provider !== row.provider ||
    saved.revision !== row.revision + 1
  )
    return Response.json({ error: "Unconfirmed" }, { status: 503 });
  const catalogNow = {
    ...data,
    policies: data.policies.map((p) => (p === row ? saved : p)),
  };
  let list: Json = { ...raw, agent_catalog: catalogNow };
  if (raw["memory_configured"] !== undefined) {
    // Only the service knows whether the saved switches are a choice now.
    // Without its answer the page claims no origin.
    const fresh: unknown = await call("/v1/projects", { signal: req.signal })
      .then((r) => (r.ok ? r.json() : undefined))
      .catch(() => undefined);
    list = { ...list, memory_configured: record(fresh) ? fresh["memory_configured"] : undefined };
  }
  update(list);
  return Response.json(policy(data, saved, list));
}

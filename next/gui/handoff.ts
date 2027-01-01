import { isTruthy } from "./truth.ts";
import {
  array,
  decodeHandoff,
  decodeHandoffView,
  record,
  Refusal,
} from "../crates/service/contract.generated.ts";
import { forkTarget } from "./forkTarget.ts";
import { linked, linkedIds } from "./linked.ts";
import { accountOf, placeOf } from "./names.ts";
import { accountId, profiles, selectProfile } from "./profiles.ts";
import { agentId, agents } from "./placements.ts";
import type { Call } from "./service.ts";

const unavailable = () =>
  new Response(
    "Check the selected agent, sources and session activity. Refresh before trying again.",
    { status: 409 },
  );

export async function handoff(
  call: Call,
  session: string,
  path: string,
  req: Request,
  choice?: unknown,
): Promise<Response> {
  const send = async (fields: unknown) => {
    const q = decodeHandoff(fields);
    if (q instanceof Refusal) return undefined;
    const reply = await call("/v1/handoff", {
      method: "POST",
      signal: req.signal,
      headers: { "content-type": "application/json" },
      body: JSON.stringify(q),
    });
    if (reply.status >= 500) throw new Error("Unconfirmed hand-over");
    if (!reply.ok) return undefined;
    const v = decodeHandoffView(await reply.json());
    return v instanceof Refusal ? undefined : v;
  };
  const read = () => send({ session, action: "read" });
  const edit = async () => {
    if (path === "context" && req.method === "GET") return read();
    if (path === "continue-here" && req.method === "POST") {
      const v = await read();
      return (v?.destination != null && v?.destination !== "") ? send({ session, action: "resume", revision: v.revision }) : undefined;
    }
    const raw: unknown = await req.json().catch(() => undefined);
    if (!record(raw)) return undefined;
    const { revision } = raw;
    if (path === "context/send" && req.method === "POST") {
      const { operation, text, content } = raw;
      if (
        raw["consume_queued_id"] != null ||
        typeof text !== "string" ||
        (content != null &&
          (!array(content) ||
            content.length > 1 ||
            content.some((c) => !record(c) || c["type"] !== "text" || c["text"] !== text)))
      )
        return undefined;
      return send({ session, action: "send", revision, operation, text });
    }
    if (path !== "context" || req.method !== "PUT" || raw["resolve_operation"] != null)
      return undefined;
    const { sources, next_agent: next } = raw;
    if (!linkedIds(sources)) return undefined;
    if (next === null && sources.length === 0)
      return send({ session, action: "stage", revision, sources });
    if (!record(next)) return undefined;
    const named = profiles(choice) !== undefined;
    const overrides = next["overrides"];
    if (
      overrides != null &&
      (!record(overrides) ||
        Object.entries(overrides).some(
          ([k, v]) => !["model", "effort"].includes(k) || typeof v !== "string" || v === "",
        ))
    )
      return undefined;
    const selected = named ? selectProfile(agents(choice), next) : next;
    if (selected == null) return undefined;
    const {
      agent_revision,
      machine_id,
      runtime_machine_id,
      cwd,
      preset,
      overrides: options,
      ...other
    } = selected;
    if (
      (agent_revision != null && agent_revision !== 1) ||
      isTruthy(preset) ||
      (runtime_machine_id != null && runtime_machine_id !== machine_id)
    )
      return undefined;
    const target = forkTarget(
      {
        ...other,
        project: cwd,
        overrides: record(options)
          ? Object.fromEntries(Object.entries(options).filter(([, v]) => v !== undefined))
          : options,
      },
      true,
    );
    if (!isTruthy(target)) return undefined;
    if (typeof target["account"] === "string")
      target["account"] = placeOf(choice, target["account"], machine_id);
    const agent = named ? { id: next["agent_id"], revision: next["agent_revision"] } : undefined;
    return send({
      session,
      action: "stage",
      revision,
      sources,
      machine: machine_id,
      target: agent != null ? { ...target, agent } : target,
    });
  };
  const v = await edit().catch(() => null);
  if (v === null)
    return new Response("Hand-over unconfirmed. Check the session before trying again.", {
      status: 503,
    });
  if (v == null) return unavailable();
  const delivery =
    (v.operation != null && v.operation !== "") && (v.destination != null && v.destination !== "")
      ? {
          operation: v.operation,
          session_id: v.destination,
          state: "accepted",
          source_trashed: false,
          source_kept: "The new agent uses this session as linked context.",
        }
      : null;
  if (path === "context/send") return delivery != null ? Response.json(delivery) : unavailable();
  if ((v.revision === 0 || Number.isNaN(v.revision))) return linked(call, session, req.signal);
  return showHandoff(v,choice,delivery);
}

function showHandoff(v:Exclude<ReturnType<typeof decodeHandoffView>,Refusal>,choice:unknown,delivery:object|null):Response{
  const available = new Set(v.available);
  const t = v.target;
  // The page sends staged overrides back when a linked source changes.
  // Profile defaults are not overrides, especially on a locked profile.
  const profile =
    isTruthy(t?.agent) ?
    agents(choice).find(
      (row) => row["id"] === t.agent?.id && row["revision"] === t.agent?.revision,
    ) : undefined;
  const overrides = {
    model: profile?.["model"] === t?.model ? undefined : t?.model,
    effort: profile?.["effort"] === t?.effort ? undefined : t?.effort,
  };
  const next_agent =
    (t?.provider != null && t?.provider !== "") && (t.account != null && t.account !== "")
      ? {
          agent_id: t.agent?.id ?? agentId(t.provider, accountOf(choice, t.account)),
          agent_revision: t.agent?.revision ?? 1,
          provider: t.provider,
          provider_account_id: accountId(choice, t.account),
          machine_id: v.machine,
          runtime_machine_id: v.machine,
          cwd: t.project,
          preset: null,
          inherit_settings: t.inherit ?? true,
          overrides,
        }
      : null;
  return Response.json({
    revision: v.revision,
    applied_revision: v.applied,
    sources: v.sources,
    next_agent,
    staged_agent: t?.agent != null ? { ...t.agent, overrides } : null,
    handoff_resumed: v.resumed,
    delivery,
    max_sources: 32,
    source_sessions: v.sources.map((id) => ({ id, available: available.has(id) })),
    pending_links: v.sources,
  });
}

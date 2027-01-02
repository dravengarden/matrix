import { isTruthy, nonEmpty } from "./truth.ts";
// The form uses the stable agent id. Only the service resolves and pins the
// selected revision under the session creation lock.
import { array, record, decodeAgentRef, Refusal } from "../crates/service/contract.generated.ts";
import { freshSignIn } from "./freshSignIn.ts";
import { accountName, accountOf, labelled } from "./names.ts";
import type { Json } from "./wire.ts";

// The old page compares this ID with the provider account on the session
// to choose a native fork. Keep service scopes in the catalog and on the wire.
export function accountId(raw: unknown, scope: string): string {
  const account = accountOf(raw, scope);
  return record(raw) && raw["session_login"] === true ? "bound-" + account : account;
}

// Only the original staging picker needs the native subscription backend name.
// The service catalog continues to use its runtime key.
export function pageBackend(raw: unknown, provider: string): string {
  return record(raw) && raw["settings_automations"] === true && provider === "codex"
    ? "codex.openai" : provider;
}

export function profiles(raw: unknown): Json[] | undefined {
  if (!record(raw) || raw["settings_agents"] !== true || !array(raw["agent_profiles"]))
    return undefined;
  return raw["agent_profiles"]
    .filter(record)
    .filter(
      (p) =>
        typeof p["id"] === "string" &&
        /^agt_[0-9a-hjkmnp-tv-z]{10}$/.test(p["id"]) &&
        typeof p["runtime"] === "string" &&
        p["runtime"] === p["backend"] &&
        typeof p["account_id"] === "string" &&
        typeof p["name"] === "string" &&
        typeof p["archived"] === "boolean" &&
        typeof p["allow_session_override"] === "boolean" &&
        !(decodeAgentRef({ id: p["id"], revision: p["revision"] }) instanceof Refusal),
    );
}

export function selectProfile(rows: Json[], asked: Json): Json | undefined {
  const agent = rows.find(
    (a) =>
      a["id"] === asked["agent_id"] &&
      a["revision"] === asked["agent_revision"] &&
      a["usable"] === true &&
      !isTruthy(a["archived"]),
  );
  if (agent == null) return undefined;
  // agents() obtains this scope from the matching placement. Never infer it
  // by stripping a prefix from a caller-supplied account ID.
  const scope = agent["account_label"];
  if (typeof scope !== "string") return undefined;
  const overrides = record(asked["overrides"]) ? asked["overrides"] : {};
  if (!isTruthy(agent["allow_session_override"]) && Object.keys(overrides).length > 0) return undefined;
  const model = overrides["model"] ?? agent["model"];
  const effort = overrides["effort"] ?? agent["effort"];
  return {
    ...asked,
    agent_id: "service:" + String(agent["runtime"]) + ":" + scope,
    agent_revision: 1,
    overrides: { model: model ?? undefined, effort: effort ?? undefined },
  };
}

function error(message: string, status = 409) {
  return Response.json({ error: { message } }, { status });
}
export async function profileRequest(
  req: Request,
  path: string,
  raw: Json,
  rows: Json[],
  call: (path: string, init: RequestInit) => Promise<Response>,
  update: (next: unknown) => void,
): Promise<Response | undefined> {
  const list = profiles(raw);
  if (list == null) return undefined;
  const match = /^\/api\/agents\/(agt_[a-z0-9]+)(?:\/(archive|duplicate|slug))?$/.exec(path);
  if (match == null && !(path === "/api/agents" && req.method === "POST")) return undefined;
  const id = match?.[1],
    verb = match?.[2];
  const source = rows.find((p) => p["id"] === id);
  if (match != null && source == null) return error("Agent not found", 404);
  if (req.method === "GET" && (verb == null || verb === "")) return Response.json(isTruthy(source) ? labelled(raw, [source])[0] : undefined);
  if ((match != null && (verb == null || verb === "") ? "PATCH" : "POST") !== req.method)
    return error("Unsupported agent change", 405);
  const input: unknown = await req.json().catch(() => null);
  if (!record(input)) return error("Invalid agent", 422);
  const { expected_revision, step_up: _, ...fields } = input;
  const draft = { ...fields };
  if (draft["runtime"] === "codex" && draft["backend"] === pageBackend(raw, "codex"))
    draft["backend"] = "codex";
  if (verb === "slug" && input["slug"] === undefined) {
    if (expected_revision !== source?.["revision"]) return error("Agent changed. Reload the list.");
    const slug = String(source?.["name"])
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "");
    return Response.json({ slug: nonEmpty(slug) ?? source?.["slug"] });
  }
  if ((match == null || (verb == null || verb === "")) && raw["session_login"] === true) {
    const accounts = raw["accounts"];
    if (!array(accounts)) return error("Account unavailable.");
    const found = accounts.filter(record).filter(a =>
      a["provider"] === draft["runtime"] && typeof a["scope"] === "string" &&
      accountOf(raw, a["scope"]) === a["scope"] && accountId(raw, a["scope"]) === draft["account_id"]);
    if (found.length !== 1) return error("Account unavailable.");
    draft["account_id"] = found[0]?.["scope"];
  }
  const edit = match == null
    ? { action: "create", draft }
    : verb === "duplicate"
      ? { action: verb, id, expected_revision: source?.["revision"], name: input["name"] }
      : verb === "archive"
        ? { action: verb, id, expected_revision }
        : verb === "slug"
          ? { action: verb, id, expected_revision, slug: input["slug"] }
          : { action: "edit", id, expected_revision, draft };
  const response = await call("/v1/settings/agents", {
    method: "POST",
    signal: req.signal,
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ operation: "agent-" + crypto.randomUUID(), edit }),
  });
  if (response.status === 428) {
    freshSignIn({ place: "agents" });
    return error("Sign in again to confirm this change.", 428);
  }
  if (response.status === 409)
    return error("Check the agent, account and revision. Reload before editing again.");
  if (!response.ok) return response;
  const result: unknown = await response.json();
  const saved = profiles({ ...raw, agent_profiles: [result] })?.[0];
  if (saved == null) return error("Agent change unconfirmed. Reload the list.", 503);
  const next = [...list];
  const i = next.findIndex((p) => p["id"] === saved["id"]);
  if (i === -1) next.push(saved);
  else next[i] = saved;
  update({ ...raw, agent_profiles: next });
  return Response.json({
    ...saved,
    backend: pageBackend(raw, String(saved["runtime"])),
    usable: !isTruthy(saved["archived"]),
    account_id: accountId(raw, String(saved["account_id"])),
    account_label: accountName(raw, String(saved["account_id"])),
  });
}

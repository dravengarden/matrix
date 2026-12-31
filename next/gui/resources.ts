import { isTruthy } from "./truth.ts";
// The original desktop reads the same person-scoped data through resource cards.
// Do not pass service rows through verbatim: some contain admission evidence.
import { record } from "../crates/service/contract.generated.ts";
import {
  decodeAgentCatalog,
  decodeSkillRead,
  Refusal,
} from "../crates/service/preferences/contract.generated.ts";
import { snapshot, reading, hold } from "./dashboard.ts";
import { accountName, labelled, machineName } from "./names.ts";
import { agents, places } from "./placements.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

function domains(raw: Json) {
  return [
    "agent",
    "workspace",
    ...(raw["settings_automations"] === true ? ["automation"] : []),
    ...(raw["settings_providers"] === true ? ["account"] : []),
    ...(raw["settings_machines"] === true ? ["machine"] : []),
    ...(raw["settings_integration"] === true ? ["skill"] : []),
    ...(raw["settings_agents"] === true ? ["route"] : []),
  ];
}
function card(
  kind: string,
  key: string,
  name: string,
  state: string,
  facts: Json,
  revision: string | number,
) {
  return { ref: kind + ":" + key, name, state, facts, rev: String(revision) };
}
async function rows(kind: string, raw: Json, call: Call, signal: AbortSignal) {
  switch (kind) {
    case "agent":
      return labelled(raw, agents(raw)).map((a) =>
        card(
          kind,
          String(a["id"]),
          String(a["name"]),
          isTruthy(a["usable"]) ? "ready" : "unavailable",
          { runtime: a["runtime"], account: a["account_label"], model: a["model"] ?? "Default" },
          String(a["revision"]),
        ),
      );
    case "workspace":
      return [...places(raw)].map(([name, machine]) =>
        card(kind, name, name, "configured", { machine: machineName(raw, machine) }, machine),
      );
    case "account": {
      const [rows, limits, usage] = await Promise.all([
        snapshot("providers", call, signal),
        raw["settings_capacity"] === true ? snapshot("capacity", call, signal) : [],
        raw["settings_usage"] === true ? snapshot("usage", call, signal) : [],
      ]);
      return rows.map((r) => {
        const limit = limits.find((l) => l.label === r.label);
        const turn =
          r.provider === "codex" ? usage.find((u) => u.label === r.label)?.turn : undefined;
        return card(
          kind,
          r.label,
          accountName(raw, r.label),
          hold(r) ?? (r.signed_in ? "Signed in" : "Not signed in"),
          {
            provider: r.provider,
            ...(limit != null
              ? {
                  machine: machineName(raw, limit.machine),
                  places: limit.holders.length + " of " + limit.maximum,
                  sessions: limit.holders.join(", "),
                }
              : {}),
            ...(turn != null ? { usage: reading(turn) } : {}),
          },
          r.generation,
        );
      });
    }
    case "machine":
      return (await snapshot("machines", call, signal)).map((r) =>
        card(
          kind,
          r.machine,
          machineName(raw, r.machine),
          r.connected ? "online" : "offline",
          {
            since: new Date(r.since_ms).toISOString(),
            used: r.used,
            ...((r.version != null && r.version !== "") ? { version: r.version } : {}),
            ...(r.maximum === undefined ? {} : { maximum: r.maximum }),
          },
          r.since_ms,
        ),
      );
    case "skill": {
      const r = await call("/v1/settings/skills", { signal });
      if (!r.ok) throw Error("Unavailable");
      const data = decodeSkillRead(await r.json());
      if (data instanceof Refusal) throw Error("Invalid skill directory");
      return data.skills.map((s) =>
        card(
          kind,
          s.id,
          s.id,
          "installed",
          { description: s.description, group: s.config_group },
          s.digest,
        ),
      );
    }
    case "route": {
      const catalog = decodeAgentCatalog(raw["agent_catalog"]);
      if (catalog instanceof Refusal) throw Error("No routing catalog");
      return catalog.policies.map((p) =>
        card(
          kind,
          p.provider,
          p.provider,
          catalog.enabled && p.settings?.enabled !== false ? "enabled" : "disabled",
          p.settings != null
            ? {
                targets: p.settings.targets.join(", "),
                preferred: p.settings.preferred,
                concurrent: p.settings.concurrent,
                per_turn: p.settings.per_turn,
              }
            : {},
          p.revision,
        ),
      );
    }
    default:
      throw Error("Unsupported resource");
  }
}
export async function resources(
  q: unknown,
  raw: unknown,
  call: Call,
  signal: AbortSignal,
): Promise<Response> {
  const refuse = () => Response.json({ error: "not_found" });
  if (!record(q)) return refuse();
  const current = record(raw) ? raw : {};
  if (q["describe"] === "domains") return Response.json(domains(current).join(" "));
  const ref = q["ref"];
  const kind = typeof ref === "string" ? ref.split(":")[0] : q["from"];
  if (typeof kind !== "string" || !domains(current).includes(kind) || q["facet"] !== undefined)
    return refuse();
  const all = await rows(kind, current, call, signal);
  const send = (v: unknown) => Response.json(v, { headers: { "cache-control": "no-store" } });
  if (ref !== undefined) {
    const match = all.find((r) => r.ref === ref);
    return match != null ? send(match) : refuse();
  }
  const start = q["cursor"] ?? "0",
    take = q["take"] ?? 8;
  if (
    typeof take !== "number" ||
    !Number.isInteger(take) ||
    take < 1 ||
    take > 100 ||
    typeof start !== "string" ||
    !/^\d{1,6}$/.test(start)
  )
    return refuse();
  const end = Number(start) + take;
  return send({
    items: all.slice(Number(start), end),
    ...(end < all.length ? { next: String(end) } : {}),
  });
}

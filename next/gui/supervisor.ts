// A session that its person wants watched for a used-up limit. The service
// says what holds it up. The page reads that in the shape of the old server.
import {
  decodeSupervisorAsk, decodeSupervisorView, fromService, record, Refusal,
  type T_BlockedAccount, type T_SupervisorHold, type T_SupervisorView,
} from "../crates/service/contract.generated.ts";
import type { Route } from "./more.ts";
import { agents } from "./placements.ts";
import type { Json } from "./wire.ts";

const PATH = /^\/api\/sessions\/(n-[A-Za-z0-9_.:-]+)\/supervisor$/u;
const MOST = 12;

/** The limit, and which one of it in time. */
const cause = (hold: T_SupervisorHold): Json => ({
  causeId: [hold.provider, hold.account, hold.group ?? "default"].join(":"),
  causeEpoch: hold.reset === undefined ? "unknown" : String(hold.reset),
  accountId: hold.account,
  providerId: hold.provider,
  quotaGroup: hold.group ?? null,
  reason: hold.reason,
  resetAtMs: hold.reset ?? null,
});

function groupOf(model: unknown): string | undefined {
  if (typeof model !== "string") return undefined;
  const name = model.toLowerCase();
  if (name.includes("argon")) return "argon";
  if (name.includes("gemini")) return "gemini";
  return name.includes("claude") || name.includes("gpt") ? "claude_gpt" : undefined;
}

/** The agents that could do the work meanwhile. Nothing is switched by itself. */
function usable(choice: unknown, blocked: readonly T_BlockedAccount[]): Json[] {
  const rows = record(choice) && Array.isArray(choice["accounts"]) ? choice["accounts"].filter(record) : [];
  // One account can have a scope of its own on each Machine.
  const closed = (account: unknown): readonly T_BlockedAccount[] => blocked.filter((b) => b.account === account ||
    rows.some((row) => row["scope"] === b.account && row["account"] === account));
  return agents(choice)
    .filter((agent) => {
      if (agent["usable"] !== true || agent["archived"] === true) return false;
      const limits = closed(agent["account_label"]);
      const group = groupOf(agent["model"]);
      return !limits.some((limit) => limit.group === undefined || limit.group === group) &&
        // Its model is not known, so one free group is enough.
        (group !== undefined || limits.length < 2);
    })
    .map((agent) => ({
      agentId: agent["id"], name: String(agent["name"]), providerId: agent["runtime"], accountId: agent["account_label"],
    }))
    .sort((a, b) => {
      const named = a.name.localeCompare(b.name);
      return named === 0 ? String(a.agentId).localeCompare(String(b.agentId)) : named;
    })
    .slice(0, MOST);
}

export function view(told: T_SupervisorView, choice: unknown, now: number): Json {
  const children = told.children.map((child) => ({
    childSessionId: child.session,
    childTitle: child.title,
    promptId: child.prompt,
    taskId: null,
    startedAtMs: child.since,
    waitingMs: Math.max(0, now - child.since),
    ...cause(child.hold),
  }));
  const hold = told.hold ?? told.children[0]?.hold;
  return {
    global_enabled: told.global,
    enabled: told.enabled,
    eligible: told.eligible,
    status: !told.global ? "disabled_globally" : !told.enabled || !told.eligible ? "off"
      : hold === undefined ? "watching" : "blocked",
    pack_available: true,
    ...(hold === undefined ? {} : {
      notice: {
        caseKind: told.hold === undefined ? "delegated_quota_hold" : "session_quota_hold",
        ...cause(hold),
        usableAgents: usable(choice, told.blocked),
        delegatedChildren: children,
      },
    }),
  };
}

/** `GET` and `PUT /api/sessions/{id}/supervisor` */
export const supervisor: Route = ({ req, url, app, ready }) => {
  const session = PATH.exec(url.pathname)?.[1];
  if (session === undefined || (req.method !== "GET" && req.method !== "PUT")) return undefined;
  return (async () => {
    await ready();
    // An older service has no such choice.
    if (!record(app.choice) || app.choice["supervisor"] !== true) return new Response(null, { status: 404 });
    let wish: unknown;
    if (req.method === "PUT") {
      const body: unknown = await req.json().catch(() => undefined);
      if (!record(body) || typeof body["enabled"] !== "boolean") return app.no("Invalid request.", 400);
      wish = body["enabled"];
    }
    const ask = decodeSupervisorAsk({ session, ...(wish === undefined ? {} : { enabled: wish }) });
    if (ask instanceof Refusal) return app.no("Invalid request.", 400);
    const reply = await app.call("/v1/supervisor", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(ask), signal: req.signal,
    });
    if (!reply.ok) return app.no("The session could not be watched.", reply.status);
    const body: unknown = await reply.json();
    const told = fromService(() => decodeSupervisorView(body));
    return told instanceof Refusal ? new Response(null, { status: 502 }) : Response.json(view(told, app.choice, Date.now()));
  })();
};

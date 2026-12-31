// A new session that begins as a copy of another one. The service copies it and
// its worker the conversation. Neither the page nor this file starts a turn.
import { record, type T_GoneItem, type T_Summary } from "../crates/service/contract.generated.ts";
import { forkTarget } from "./forkTarget.ts";
import { acknowledged, type Service } from "./service.ts";
import type { Json } from "./wire.ts";

export type Copied =
  | { readonly state: "done"; readonly session: string }
  | { readonly state: "refused" | "unclear"; readonly reason: string };

const refused = (reason: string): Copied => ({ state: "refused", reason });

/** The copy has the name of its operation, so asking again finds the same one. */
export async function copyId(source: string, operation: string): Promise<string> {
  const text = new TextEncoder().encode(JSON.stringify([source, operation]));
  const bytes = new Uint8Array(await crypto.subtle.digest("SHA-256", text));
  return "n-" + Array.from(bytes.slice(0, 16), (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function fork(service: Service, source: string, body: unknown, linked = false, pinned?: T_Summary["agent"],
  place: (account: string, project: unknown) => string = (account) => account): Promise<Copied> {
  if (!record(body) || typeof body["operation"] !== "string") return refused("Invalid fork.");
  const { operation, message_id: message, agent_id, ...rest } = body;
  // Native copies inherit the source's saved revision in the service. Never
  // resolve its id against a newer catalog or drop a different target.
  const inherit = !linked && pinned != null && agent_id === pinned.id;
  if (inherit === true && (rest["provider"] != null || rest["provider_account_id"] != null))
    return refused("Conflicting fork target.");
  const target = forkTarget(inherit === true ? rest : { ...rest, agent_id }, linked);
  if (target === false || (message != null && (linked || typeof message !== "string")))
    return refused("This fork target or workspace copy is unavailable. Nothing was sent.");
  if (typeof target?.["account"] === "string")
    target["account"] = place(target["account"], target["project"]);
  const session = await copyId(source, operation);
  const request = {
    tag: "fork",
    ...(target != null ? {target} : {}),
    operation,
    session,
    source,
    ...(typeof message === "string" ? { message } : {}),
  };
  const answer = await service.command(request);
  if (answer.tag === "unknown" && await service.confirmed(session, operation))
    return { state: "done", session };
  if (answer.tag === "refused") return refused(answer.reason.replace(/^not accepted: /, "Not forked: "));
  if (answer.tag === "signed_out") return refused("Sign in again. Nothing was changed.");
  return acknowledged(answer, "accepted", session, operation)
    ? { state: "done", session }
    : {
        state: "unclear",
        reason: "Not confirmed. Look for the new session in the list before acting.",
      };
}

/** Why this session cannot be copied, as the service would say. */
export function notForkable({ provider, call, project }: {provider?:string;call?:unknown;project?:unknown}): string | undefined {
  if (provider !== "codex") return "Only Codex sessions can be forked in the new Matrix";
  if (call !== undefined) return "A managed call cannot be forked";
  return project === undefined ? "Only a session with its own worktree can be forked" : undefined;
}

/** The sessions whose conversation this one continues, its own source first. Of a
 *  deleted one the service keeps the part that a copy still shows. */
export function lineage(
  row: (session: string) => T_Summary | undefined,
  session: string,
  deleted: (session: string) => T_GoneItem | undefined = () => undefined,
): Json[] {
  const hops: Json[] = [];
  const seen = new Set([session]);
  const own = row(session);
  let child: Pick<T_GoneItem, "session" | "forked"> | undefined = own;
  while (own !== undefined && child?.forked !== undefined && !seen.has(child.forked.session)) {
    const { session: id, before }: { session: string; before: number } = child.forked;
    seen.add(id);
    const source = row(id);
    const gone = source === undefined ? deleted(id) : undefined;
    hops.push({
      depth: hops.length + 1,
      session_id: id,
      child_session_id: child.session,
      kind: "native_fork",
      before_seq: before,
      title: source === undefined || source.title === "" ? id : source.title,
      // A copy has the agent of its source.
      provider: own.provider,
      parent_state:
        gone !== undefined ? "purged" : source?.trashed_ms === undefined ? "live" : "trashed",
      history_state:
        source !== undefined ? "live" : gone?.archived === true ? "archived" : "unavailable",
      edge_version: 1,
      segment_id: null,
      created_at_ms: (row(child.session) ?? own).created_ms,
    });
    child = source ?? gone;
  }
  return hops;
}

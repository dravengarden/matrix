// A new session that begins as a copy of another one. The service copies it and
// its worker the conversation. Neither the page nor this file starts a turn.
import { record, type T_Summary } from "../crates/service/contract.generated.ts";
import { forkTarget } from "./forkTarget.ts";
import type { Service } from "./service.ts";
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

export async function fork(service: Service, source: string, body: unknown, linked = false, pinned?: T_Summary["agent"]): Promise<Copied> {
  if (!record(body) || typeof body["operation"] !== "string") return refused("Invalid fork.");
  const { operation, message_id: message, agent_id, ...rest } = body;
  // Native copies inherit the source's saved revision in the service. Never
  // resolve its id against a newer catalog or drop a different target.
  const inherit = !linked && pinned && agent_id === pinned.id;
  if (inherit && (rest["provider"] != null || rest["provider_account_id"] != null))
    return refused("Conflicting fork target.");
  const target = forkTarget(inherit ? rest : { ...rest, agent_id }, linked);
  if (target === false || (message != null && (linked || typeof message !== "string")))
    return refused("This fork target or workspace copy is unavailable. Nothing was sent.");
  const session = await copyId(source, operation);
  const request = {
    tag: "fork",
    ...(target ? {target} : {}),
    operation,
    session,
    source,
    ...(typeof message === "string" ? { message } : {}),
  };
  let answer = await service.command(request);
  // The first answer was lost. This asks for the same receipt again.
  if (answer.tag === "unknown") answer = await service.command(request);
  if (answer.tag === "refused") return refused(answer.reason.replace(/^not accepted: /, "Not forked: "));
  if (answer.tag === "signed_out") return refused("Sign in again. Nothing was changed.");
  return answer.tag === "ok" &&
    answer.response.tag === "accepted" &&
    answer.response.operation === operation &&
    answer.response.session === session
    ? { state: "done", session }
    : {
        state: "unclear",
        reason: "Not confirmed. Look for the new session in the list, or fork again to check.",
      };
}

/** Why this session cannot be copied, as the service would say. */
export function notForkable({ provider, parent, project }: T_Summary): string | undefined {
  if (provider !== "codex") return "Only Codex sessions can be forked in the new Matrix";
  if (parent !== undefined) return "A session made by an agent call cannot be forked";
  return project === undefined ? "Only a session with its own worktree can be forked" : undefined;
}

/** The sessions whose conversation this one continues, its own source first. */
export function lineage(row: (session: string) => T_Summary | undefined, session: string): Json[] {
  const hops: Json[] = [];
  const seen = new Set([session]);
  let child = row(session);
  while (child?.forked !== undefined && !seen.has(child.forked.session)) {
    const { session: id, before } = child.forked;
    seen.add(id);
    const source = row(id);
    hops.push({
      depth: hops.length + 1,
      session_id: id,
      child_session_id: child.session,
      kind: "native_fork",
      before_seq: before,
      title: source === undefined || source.title === "" ? id : source.title,
      provider: child.provider,
      parent_state: source?.trashed_ms === undefined ? "live" : "trashed",
      history_state: source === undefined ? "unavailable" : "live",
      edge_version: 1,
      segment_id: null,
      created_at_ms: child.created_ms,
    });
    child = source;
  }
  return hops;
}

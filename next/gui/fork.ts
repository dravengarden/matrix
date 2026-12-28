// A new session that begins as a copy of another one. The service copies it and
// its worker the conversation. Neither the page nor this file starts a turn.
import { record, type T_GoneItem, type T_Summary } from "../crates/service/contract.generated.ts";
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

export async function fork(service: Service, source: string, body: unknown): Promise<Copied> {
  if (!record(body) || typeof body["operation"] !== "string") return refused("Invalid fork.");
  const { operation, message_id: message, ...rest } = body;
  // Everything else would change the copy, which the service does not do.
  const other = Object.entries(rest).some(
    ([, value]) => value !== undefined && value !== null && !(record(value) && Object.keys(value).length === 0),
  );
  if (other)
    return refused("A fork keeps the agent, project and settings of its source. Nothing was sent.");
  const session = await copyId(source, operation);
  const request = {
    tag: "fork",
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

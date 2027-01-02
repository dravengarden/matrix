import { isTruthy } from "./truth.ts";
import { decodeRequest, record, Refusal } from "../crates/service/contract.generated.ts";
export const commands = "/v1/commands";
export const numbered:ReadonlySet<string> = new Set([
  "/v1/activity/stop", "/v1/calls/stop", "/v1/calls/dismiss", "/v1/drafts/time", "/v1/drafts/move",
  "/v1/reviews", "/v1/handoff",
]);
const routes = new Set([
  "/v1/drafts/order", "/v1/drafts/library/mutations", "/v1/folders", "/v1/pins", "/v1/pins/file", "/v1/queue/lease",
  "/v1/settings/agents", "/v1/settings/skills", "/v1/settings/layout",
  "/v1/settings/cache", "/v1/cache/choice",
]);
export type Data = string | Uint8Array<ArrayBuffer>;
export type Write = { path: string; method: string; headers: [string,string][]; body: Data };
export function message(body: Data):Record<string,unknown> {
  const q: unknown = typeof body === "string" ? JSON.parse(body) : {};
  return record(q) ? q : {};
}
export function command(path: string):boolean {
  return path === commands || /^\/accounts\/[\w-]+\/v1\/commands$/u.test(path);
}
export function group({ path, method, body, headers }: Write, legacy=false): string | undefined {
  const q = message(body);
  const tag = q["tag"];
  const session = typeof q["session"] === "string" ? q["session"] : path;
  if (method === "PUT" && /^\/v1\/uploads\/[a-f0-9]{64}$/u.test(path))
    // Two files of a message are on their way at once, the same file only once.
    return legacy ? new Headers(headers).get("matrix-session") ?? path
      : "upload:" + (new Headers(headers).get("matrix-session") ?? "") + path;
  if (method !== "POST" && method !== "PUT") return;
  if (command(path)) {
    if (tag === "close") return "close:" + session;
    const req = decodeRequest(q);
    if (req instanceof Refusal || !("operation" in req) || tag === "lookup") return;
    // Pause must be able to overtake an unanswered Resume,
    // including one owned by another tab in this browser's journal.
    if (req.tag === "pause" && req.paused && (!legacy || (req.pause_mark != null && req.pause_mark !== ""))) return "pause:" + session;
    if (!legacy && tag === "hibernate") return "provider:" + session;
    return tag === "stop" ? "stop:" + session : session;
  }
  if (/^\/v1\/account(?:\/[\w-]+)?$/u.test(path))
    return tag === "begin_login" || tag === "cancel_login" ? path : undefined;
  if (path === "/v1/delivery-policy" && isTruthy(q["policy"])) return legacy ? session : "policy:" + session;
  if (path === "/v1/trash" && (tag === "erase" || tag === "keep_for")) return path;
  if (path === "/v1/push" && tag === "choose") return path;
  if (routes.has(path)) return session;
  if (!numbered.has(path) || typeof q["operation"] !== "string" || (path === "/v1/handoff" && q["action"] !== "send")) return;
  return path.endsWith("/stop") ? "stop:" + session : session;
}

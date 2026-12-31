import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

export const session = "n-queue";
export const summary = {
  title: "queue",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 3,
  last: 0,
  session: "n-queue",
  provider: "codex",
  start: { tag: "ready" },
};
export const waiting = (prompt: string, extra: Json = {}): Json => ({
  prompt,
  text: `text ${prompt}`,
  state: { tag: "waiting", reason: { tag: "queued" } },
  ...extra,
});
export type Reply = (body: Json) => Response | Promise<Response>;
export function open(items: readonly Json[], queue: Json | undefined, change: Reply, offers: Json = {}, busyMs = 300, sendingMs?: number): {
  line:Matrix; sent:Json[]; messages:Json[]; ready:Promise<void>;
  history:{tag:string;summary:typeof summary & {paused?:boolean;holds?:string[]};items:readonly Json[];queue?:Json}
} {
  const sent: Json[] = [];
  const messages: Json[] = [];
  const initial:typeof summary & {paused?:boolean;holds?:string[]}=summary;
  const history = { tag: "record", summary:initial, items, ...(queue === undefined ? {} : { queue }) };
  const line = new Matrix(
    new Service(async (path, init) => {
      const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
      if (!record(body)) throw new Error("expected object");
      if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
      if (body["tag"] === "history") return Response.json(history);
      sent.push(body);
      return change(body);
    }), undefined, 1000, busyMs, undefined, sendingMs,
  );
  const ready = line.connect((m) => messages.push(m), offers).then(() => line.changed(session));
  return { line, sent, messages, ready, history };
}
export const accept: Reply = (body) =>
  Response.json({ tag: "accepted", session, operation: body["operation"] });
export const three:Json[] = [waiting("a"), waiting("b"), waiting("c")];


export const kept = (prompt: string, extra: Json = {}): Json => ({
  ...waiting(prompt, extra),
  state: { tag: "kept", reason: "Removed." },
});

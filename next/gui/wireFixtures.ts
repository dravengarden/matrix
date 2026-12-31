import { record, decodeEvent, Refusal } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import { type Json } from "./wire.ts";

export const session = "n-recorded";
export const summary = {
  title: "recording",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  last: 0,
  session: "n-recorded",
  provider: "codex",
  start: { tag: "ready" },
};
export const listing:{tag:string;sessions:(typeof summary)[]} = { tag: "listing", sessions: [summary] };
export const history:{tag:string;summary:typeof summary;items:Json[]} = { tag: "record", summary, items: [] };
export const object = (value: unknown): Json => {
  if (!record(value)) throw new Error("expected object");
  return value;
};
export const parse = (text: unknown): Json => {
  if (typeof text !== "string") throw new Error("expected JSON text");
  return object(JSON.parse(text));
};
export function stored(raw: unknown):import("./wire.ts").Frame {
  const event = decodeEvent(raw);
  if (event instanceof Refusal) throw new Error(event.field);
  return event;
}
export function frame(position: number, event: Json, id:string = session, epoch = "one"):import("./wire.ts").Frame {
  return stored({
    position,
    frame: JSON.stringify({
      type: "runtime",
      frame: {
        type: "worker_event",
        session_id: id,
        runtime_seq: position,
        worker_epoch: epoch,
        event,
      },
    }),
  });
}
export const update = {
  event: "update",
  update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "abc" } },
};
export const page = (events: readonly unknown[], last:number = events.length):{events:readonly unknown[];first:number;last:number} => ({
  events,
  first: last === 0 ? 0 : 1,
  last,
});
export const client = (answer: (body: Json) => unknown): Matrix =>
  new Matrix(new Service(async (_, init) => Response.json(answer(parse(init.body)))));

// Reference: src/remote_runtime.rs apply_worker_status and event projection,
// src/core.rs set_status_if_revision, components/store/src/agent_model.rs Event.
// The session position replaces Hub sequence. Only the user echo has the public ID.

export const asking = async (id: string, options: readonly string[], request:string = id): Promise<{sent:Json[];errors:()=>unknown[];choose:(option:string)=>Promise<void>}> => {
  const sent: Json[] = [];
  const out: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "approve") {
      sent.push(body);
      return { tag: "accepted", session, operation: body["operation"] };
    }
    if (body["tag"] !== "history") return page([]);
    const approval = {
      tag: "approval",
      epoch: 1,
      sequence: 2,
      request,
      question: "ask",
      options,
    };
    return {
      ...history,
      items: [{ prompt: "op", text: "ask", state: { tag: "running", approval } }],
    };
  });
  await line.connect((message) => out.push(message));
  await line.bootstrap(session);
  const errors = () => out.filter((m) => m["type"] === "error").map((m) => m["message"]);
  const choose = (option: string) =>
    line.receive({ type: "permission", session_id: session, request_id: id, option_id: option });
  return { sent, errors, choose };
};

import { expect, test } from "bun:test";
import { decodeSummary, record, Refusal, type T_Summary } from "../crates/service/contract.generated.ts";
import { readObject } from "./fixture/inspect.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import { folded, type Family } from "./watches.ts";

const row = (session: string, more: object = {}) => ({
  session, title: session, provider: "codex", created_ms: 1, changed_ms: 2, activity: "idle",
  approvals: 0, questions: 0, queued: 0, last: 0, start: { tag: "ready" }, ...more,
});
const summary = (session: string, more: object = {}): T_Summary => {
  const read = decodeSummary(row(session, more));
  if (read instanceof Refusal) throw new Error(read.field);
  return read;
};
const asked = { tag: "approval", epoch: 2, sequence: 3, request: "deploy-1", question: "Deploy?", options: ["yes", "no"] };
const frame = (session: string, toolCall: object) => JSON.stringify({
  type: "runtime",
  frame: {
    type: "worker_event", session_id: session, worker_epoch: "w", runtime_seq: 9,
    event: {
      event: "permission_request", request_id: "deploy-1", tool_call: toolCall,
      options: [{ optionId: "yes", name: "Yes", kind: "allow_once" }, { optionId: "no", name: "No", kind: "reject_once" }],
    },
  },
});

test("the parent shows its task and answers it before anybody opened the task", async () => {
  const sent: unknown[] = [];
  const asks: unknown[] = [];
  const shown: unknown[] = [];
  const child = row("n-child", {
    parent: "n-parent", activity: "busy", approvals: 1,
    options: [{ id: "model", type: "select", currentValue: "gpt-6.3-astra", options: [] }],
  });
  const call = async (path: string, init: RequestInit): Promise<Response> => {
    if (typeof init.body !== "string") throw new Error("missing request");
    const body: unknown = readObject(init.body);
    if (!record(body)) throw new Error("invalid request");
    if (path === "/v1/delegated") {
      asks.push(body);
      return Response.json({
        watches: [{ child: "n-child", prompt: "p-1", created: true, running: true, offline: false, started: 1000, task: "deploy-task" }],
        inputs: [{ child: "n-child", request: "deploy-1", position: 7, since: 2000,
          frame: frame("n-child", { title: "Deploy\nnow", rawInput: { command: "make deploy\nsecret", body: "hidden" } }) }],
      });
    }
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [row("n-parent"), child] });
    if (body["tag"] === "history" && body["session"] === "n-child")
      return Response.json({ tag: "record", summary: child,
        items: [{ prompt: "p-1", text: "go", state: { tag: "running", approval: asked } }] });
    if (body["tag"] === "approve") {
      sent.push(body);
      return Response.json({ tag: "accepted", session: "n-child", operation: body["operation"] });
    }
    return Response.json({ events: [], first: 0, last: 0 });
  };
  const line = new Matrix(new Service(call));
  await line.connect((message) => void shown.push(message));
  const answer: unknown = await (await line.watches.read(call, "n-parent", line.family(), new AbortController().signal)).json();
  const input = {
    child: "n-child", request_id: "deploy-1", seq: 7, kind: "permission", title: "Deploy", summary: "Deploy\ncommand: make deploy",
    options: [{ id: "yes", label: "Yes", kind: "allow_once" }, { id: "no", label: "No", kind: "reject_once" }],
  };
  expect(asks).toEqual([{ session: "n-parent", children: ["n-child"] }]);
  expect(answer).toEqual({
    watches: [{
      sender: "n-parent", target: "n-child", prompt: "p-1", kind: "create", task_id: "deploy-task",
      started_at_ms: 1000, state: "running", attention: "approval", attention_since_ms: 2000,
      last_reminder: { kind: "approval", at_ms: 122_000 }, preset: null, provider: "codex",
      model: "gpt-6.3-astra", reasoning: null, inputs: [input],
    }],
    child_inputs: [{ child: "n-child", task: "deploy-task", relation: "delegation", input }],
  });

  await line.receive({ type: "permission", session_id: "n-child", request_id: "deploy-0", option_id: "yes" });
  expect(sent).toEqual([]);
  await line.receive({ type: "permission", session_id: "n-child", request_id: "deploy-1", option_id: "yes" });
  expect(sent).toMatchObject([{ tag: "approve", session: "n-child", request: "deploy-1", epoch: 2, sequence: 3, option: "yes" }]);
  expect(sent[0]).not.toHaveProperty("position");

  // A service that compares the place gets the one of the shown question, and
  // no answer leaves without it.
  sent.length = 0;
  await line.connect((message) => void shown.push(message), { answer_position: true });
  await line.receive({ type: "permission", session_id: "n-child", request_id: "deploy-1", option_id: "yes" });
  expect(sent).toEqual([]);
  await line.receive({ type: "permission", session_id: "n-child", request_id: "deploy-1", seq: 7, option_id: "yes" });
  expect(sent).toMatchObject([{ tag: "approve", request: "deploy-1", sequence: 3, position: 7 }]);
  line.close();
});

test("only what the sidebar folds below a session asks there", () => {
  const rows = [
    summary("n-root"), summary("n-task", { parent: "n-root" }), summary("n-deep", { parent: "n-task" }),
    summary("n-fork", { forked: { session: "n-root", before: 1 } }), summary("n-cut", { parent: "n-root" }),
    summary("n-below-cut", { parent: "n-cut" }), summary("n-filed", { parent: "n-root" }),
    summary("n-trash", { parent: "n-root", trashed_ms: 1 }), summary("n-call", { parent: "n-root", call: {id:"c-1",purpose:"review",state:"open",notice:"none"} }), summary("n-other"),
  ];
  const family: Family = {
    rows, choice: {}, title: (r) => r.title, options: () => [],
    detached: (session) => session === "n-cut",
    together: (child) => child.session !== "n-filed",
    managed: (r) => r.session === "n-call",
  };
  const below = (root: string): string[] => folded(family, root).map((r) => r.session);
  expect(below("n-root")).toEqual(["n-task", "n-deep", "n-fork"]);
  expect(below("n-cut")).toEqual(["n-below-cut"]);
  expect(below("n-task")).toEqual([]);
});

test("a new request at the same count makes the answer of the parent stale", async () => {
  const line = new Matrix(new Service(async () => Response.json({ watches: [], inputs: [] })));
  const call = async (): Promise<Response> => Response.json({ watches: [], inputs: [] });
  const at = (order: number, more: object = {}) =>
    summary("n-child", { parent: "n-root", approvals: 1, order, ...more });
  await line.watches.read(call, "n-root", line.family(), new AbortController().signal);
  expect(line.watches.changed(at(1))).toEqual(["n-root"]);
  expect(line.watches.changed(at(1))).toEqual([]);
  expect(line.watches.changed(at(2))).toEqual(["n-root"]);
});

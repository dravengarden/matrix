import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { callAnchorsOf } from "./backgroundTaskSummaries";
import { derive } from "./derive";
import type { Envelope } from "./protocol";
import { summarizeToolRow } from "./tools/rowSummary";

const ID = `c-${"d5".repeat(32)}`;
const OTHER = `c-${"a1".repeat(32)}`;
const reply = (value: unknown) => ({
  result: { content: [{ type: "text", text: JSON.stringify(value) }], structuredContent: null, _meta: null },
  error: null,
});
const update = (seq: number, body: Record<string, unknown>) =>
  ({ session_id: "n-a", seq, kind: "update", update: body }) as unknown as Envelope;
const begun = (seq: number, id: string, tool: string, args: unknown) =>
  update(seq, {
    sessionUpdate: "tool_call", toolCallId: id, title: `mcp.matrix.${tool}`, kind: "execute",
    status: "in_progress", rawInput: { server: "matrix", tool, arguments: args },
  });
const ended = (seq: number, id: string, value: unknown, status = "completed") =>
  update(seq, { sessionUpdate: "tool_call_update", toolCallId: id, status, rawOutput: reply(value) });
const anchor = (seq: number, callId: string) =>
  update(seq, { sessionUpdate: "cowboy_call_anchor", callId, requestId: callId });
const said = (seq: number, text: string) =>
  update(seq, { sessionUpdate: "agent_message_chunk", messageId: "m", content: { type: "text", text } });
const start = (seq: number, id = "t1") =>
  begun(seq, id, "matrix_execute", { action: "review.start", operation: "op-1", arguments: {} });
const accepted = { schema: 1, state: "ok", value: { call_id: ID, state: "running" } };
const rows = (timeline: Envelope[]) =>
  derive(timeline).map((item) => item.kind === "call" ? `call ${item.callId === ID ? "own" : "other"}` : item.kind);

test("an old session shows the started Call behind its tool card", () => {
  const timeline = [start(5), ended(6, "t1", accepted), said(7, "Waiting.")];
  assertEquals(rows(timeline), ["tool", "call own", "message"]);
  const items = derive(timeline);
  assertEquals(new Set(items.map((item) => item.key)).size, 3);
  assertEquals(callAnchorsOf(items).get(ID)?.seq, 5);
  // A reload holds the same rows while an answer grows.
  assertEquals(rows([...timeline, said(8, " More.")]), ["tool", "call own", "message"]);
});

test("the service's anchor and the tool card make one row", () => {
  assertEquals(rows([start(5), anchor(6, ID), ended(7, "t1", accepted)]), ["tool", "call own"]);
  assertEquals(rows([start(5), anchor(6, ID)]), ["tool", "call own"]);
  assertEquals(rows([start(5), ended(6, "t1", accepted), start(7, "t2"), ended(8, "t2", accepted)]),
    ["tool", "call own", "tool"]);
});

test("only the card that started a Call places one", () => {
  const read = (code: string) => begun(5, "t1", "matrix_read", { code });
  assertEquals(rows([read(`return matrix.calls.result("${OTHER}")`), ended(6, "t1", { call_id: OTHER })]), ["tool"]);
  const cancel = begun(5, "t1", "matrix_execute", { action: "calls.cancel", operation: ID, arguments: {} });
  assertEquals(rows([cancel, ended(6, "t1", accepted)]), ["tool"]);
  const refused = { schema: 1, state: "error", error: { code: "capacity", message: "open call limit" } };
  assertEquals(rows([start(5), ended(6, "t1", refused, "failed")]), ["tool"]);
});

test("reading an unfinished Call is not an error", () => {
  const pending = { state: "error", error: { code: "not_ready", message: "the call is still running or queued" } };
  const read = begun(5, "t1", "matrix_read", { code: `return matrix.calls.result("${ID}")` });
  const [item] = derive([read, ended(6, "t1", pending, "failed")]);
  if (item?.kind !== "tool") throw new Error("missing tool");
  assertEquals(item.status, "completed");
  const row = summarizeToolRow(item);
  assertEquals([row.result, row.error], ["not finished yet", ""]);
  const broken = { state: "error", error: { code: "call_unavailable", message: "no such call" } };
  const [failed] = derive([read, ended(6, "t1", broken, "failed")]);
  assertEquals(failed?.kind === "tool" && failed.status, "failed");
});

test("failed shell output cannot become an unfinished Matrix call", () => {
  const pending = '{"state":"error","error":{"code":"not_ready"}}';
  for (const text of [pending, pending + "\nerror: test failed"]) {
    const [shell] = derive([
      update(1, { sessionUpdate: "tool_call", toolCallId: "sh", title: "cargo test", kind: "execute", rawInput: { command: "cargo test" } }),
      update(2, { sessionUpdate: "tool_call_update", toolCallId: "sh", status: "failed", rawOutput: { exit_code: 1, formatted_output: text } }),
    ]);
    assertEquals(shell?.kind === "tool" && shell.status, "failed");
  }
});

test("only the outer Matrix error code changes failed status", () => {
  const read = begun(1, "m", "matrix_read", {});
  const pending = { state: "error", error: { code: "not_ready" } };
  for (const value of [{ state: "error", error: { code: "other", cause: pending } }, { nested: pending }]) {
    const [item] = derive([read, ended(2, "m", value, "failed")]);
    assertEquals(item?.kind === "tool" && item.status, "failed");
  }
});

test("a generated call row retains its tool and the rest of the visual budget", async () => {
  const { retainedEventCountForRows } = await import("./timelineRetention");
  const timeline = Array.from({ length: 100 }, (_, i) => {
    const seq = 1 + i * 22;
    const id = String(i);
    return [start(seq, id), ...Array.from({ length: 20 }, (_, j) =>
      update(seq + j + 1, { sessionUpdate: "tool_call_update", toolCallId: id, status: "in_progress" })),
      ended(seq + 21, id, i === 52 ? accepted : {})];
  }).flat();
  assertEquals(derive(timeline).at(-48)?.key, "1145.5");
  assertEquals(retainedEventCountForRows(timeline, 120, 48), 1056);
});

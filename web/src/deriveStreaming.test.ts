import { test } from "bun:test";
import { assert, assertEquals, assertStrictEquals } from "../../tools/test-assert.ts";
import { derive } from "./derive";
import type { AcpUpdate, Envelope } from "./protocol";
import { applyEnvelope, mergeEvents } from "./storeTimeline";

function update(seq: number, update: AcpUpdate): Envelope {
  return { session_id: "s", kind: "update", seq, update };
}

function chunk(seq: number, text: string, thought = false, messageId = "m"): Envelope {
  return update(seq, {
    sessionUpdate: thought ? "agent_thought_chunk" : "agent_message_chunk",
    content: { type: "text", text },
    messageId,
  });
}

function watchReads(object: object, key: string, count: () => void): () => void {
  const descriptor = Object.getOwnPropertyDescriptor(object, key)!;
  Object.defineProperty(object, key, {
    configurable: true,
    enumerable: true,
    get() {
      count();
      return descriptor.value;
    },
  });
  return () => Object.defineProperty(object, key, descriptor);
}

test("ci-count: 1,000 assistant deltas visit zero historical envelopes or row keys after 5,000 events", () => {
  const history = Array.from({ length: 5000 }, (_, i) => chunk(i + 1, "history", false, String(i)));
  const initial = [...history, chunk(5001, "", true)];
  let timelines = new Map([["s", initial]]);
  const prefix = derive(initial);
  assertEquals(prefix.length, 5000);
  let visits = 0;
  let keys = 0;
  const restore = [
    ...history.map((env) => watchReads(env, "kind", () => visits++)),
    ...history.map((env) => watchReads(env, "seq", () => visits++)),
    ...prefix.map((row) => watchReads(row, "key", () => keys++)),
  ];
  const checkpoints: Envelope[][] = [];
  for (let i = 1; i <= 1000; i++) {
    const thought = i <= 500;
    const text = thought ? [" ", "<!--", " -->", "step"] : ["![a](cowboy-", "att:x)", "a ", " b"];
    const event = chunk(5001 + i, text[(i - 1) % 4]!, thought);
    timelines = applyEnvelope(timelines, event);
    const current = timelines.get("s")!;
    const rows = derive(current);
    assertStrictEquals(rows, derive(current));
    assertStrictEquals(rows[i], prefix[i]);
    if (i <= 5 || (i >= 500 && i <= 505) || i === 1000) checkpoints.push(current);
  }
  assertEquals(visits, 0);
  assertEquals(keys, 0);
  for (const undo of restore) undo();
  for (const timeline of checkpoints) {
    const rows = derive(timeline);
    assert(rows.slice(0, prefix.length).every((row, index) => row === prefix[index]));
    // A fresh array has neither live ancestry nor a derivation cache entry.
    assertEquals(rows, derive(timeline.slice()));
  }
});

test("batched replacements skip only certified edits and keep raw sequence deduplication", () => {
  const history = [chunk(1, "prior", false, "prior"), chunk(2, "a")];
  const first = derive(history);
  let timelines = new Map([["s", history]]);
  let visits = 0;
  const restore = watchReads(history[0]!, "kind", () => visits++);
  for (const seq of [3, 4, 5]) timelines = applyEnvelope(timelines, chunk(seq, String(seq)));
  assertStrictEquals(applyEnvelope(timelines, chunk(3, "duplicate")), timelines);
  const current = timelines.get("s")!;
  const rows = derive(current);
  assertEquals(visits, 0);
  restore();
  assertStrictEquals(rows[0], first[0]);
  assertEquals(rows, derive(current.slice()));
  assertEquals(first, derive(history.slice()));
});

test("reconciliation, history, clear and ambiguous grouping match the full fold", () => {
  const tool = update(10, { sessionUpdate: "tool_call", toolCallId: "t", status: "pending" });
  let timelines = new Map([["s", [tool, chunk(20, "start")]]]);
  derive(timelines.get("s")!);
  function check() {
    const timeline = timelines.get("s")!;
    assertEquals(derive(timeline), derive(timeline.slice()));
  }
  function apply(event: Envelope) {
    timelines = applyEnvelope(timelines, event);
    check();
  }
  apply(chunk(25, " more"));
  timelines = mergeEvents(timelines, "s", [chunk(2, "prepend")]);
  check();
  let visits = 0;
  const restore = watchReads(tool, "kind", () => visits++);
  timelines = applyEnvelope(timelines, chunk(23, " late"));
  derive(timelines.get("s")!);
  assert(visits > 0);
  restore();
  check();
  timelines = mergeEvents(timelines, "s", [chunk(20, "snapshot"), chunk(26, " replay")]);
  check();
  apply(chunk(27, " joined"));
  timelines = mergeEvents(timelines, "s", [chunk(1, "earlier")]);
  check();
  // A reconciled tool between paints must invalidate the pending tail.
  timelines = applyEnvelope(timelines, chunk(28, " first"));
  timelines = applyEnvelope(
    timelines,
    update(29, {
      sessionUpdate: "tool_call_update",
      toolCallId: "t",
      status: "completed",
    }),
  );
  apply(chunk(30, " second"));
  apply(update(31, { sessionUpdate: "context_cleared" }));
  assertEquals(timelines.get("s")!.length, 1);
  apply(chunk(32, "", true));
  apply(chunk(33, "thinking", true));
  apply(chunk(34, " together", true, "different"));
  apply(chunk(35, " again", true, "different"));
  apply(chunk(36, "new answer"));
  apply({ session_id: "s", seq: 37, kind: "lifecycle", status: "busy" });
  apply(chunk(38, " still same answer"));
  apply(chunk(39, " continued"));
});

test("an assistant message of only whitespace paints no row until it has text", () => {
  const blank = [chunk(1, "thinking", true), chunk(2, "\n", false, "step-116")];
  assertEquals(derive(blank).map((row) => row.kind), ["thought"]);
  let timelines = new Map([["s", blank]]);
  timelines = applyEnvelope(timelines, chunk(3, " ", false, "step-116"));
  assertEquals(derive(timelines.get("s")!).map((row) => row.kind), ["thought"]);
  timelines = applyEnvelope(timelines, chunk(4, "answer", false, "step-116"));
  const current = timelines.get("s")!;
  assertEquals(derive(current).map((row) => row.kind), ["thought", "message"]);
  assertEquals(derive(current), derive(current.slice()));
});

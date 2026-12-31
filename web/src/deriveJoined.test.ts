import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { derive } from "./derive";
import type { Envelope } from "./protocol";
import { applyEnvelope, mergeSnapshot } from "./storeTimeline";

const id = "n-answer";
function piece(seq: number, text: string, messageId = "m", thought = false): Envelope {
  return {
    session_id: id,
    seq,
    kind: "update",
    update: {
      sessionUpdate: thought ? "agent_thought_chunk" : "agent_message_chunk",
      messageId,
      content: { type: "text", text },
    },
  };
}

test("a batch extending a long answer does not revisit the painted prefix, even after overlap", () => {
  let reads = 0;
  const first = piece(1, "1");
  const prefix = new Proxy(first, {
    get(target, key) {
      reads++;
      return Reflect.get(target, key);
    },
  });
  let state = new Map([
    [id, [prefix, ...Array.from({ length: 999 }, (_, i) => piece(i + 2, "x"))]],
  ]);
  const current = () => state.get(id) ?? [];
  for (const start of [1001, 1012]) {
    const before = derive(current());
    const snapshot = JSON.stringify(before);
    reads = 0;
    for (let n = start; n < start + 10; n++) state = applyEnvelope(state, piece(n, String(n)));
    const result = derive(current());
    assertEquals(reads, 0);
    assertEquals(result, derive([...current()]));
    assertEquals(JSON.stringify(before), snapshot);
    const overlap = current()
      .slice(-5)
      .map((e) => ({ ...e }));
    state = mergeSnapshot(state, id, [...overlap, piece(start + 10, "!")]);
    assertEquals(current().length, start + 10);
    assertEquals(derive(current()), derive([...current()]));
  }
});

test("mixed batches, hidden rows, split thought separators and late inserts match a fresh fold", () => {
  let state = new Map<string, Envelope[]>();
  const image: Envelope = {
    session_id: id,
    seq: 9,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      messageId: "b",
      content: { type: "image", data: "AA==" },
    },
  };
  for (const batch of [
    [piece(1, " ")],
    [piece(2, "a"), piece(3, "b")],
    [piece(4, "first<!", "t", true)],
    [piece(5, "-- ", "t", true), piece(6, "-->second", "t", true)],
    [piece(7, "continued", "t", true), piece(8, "next", "b")],
    [image, piece(10, "end", "b")],
    [piece(12, "late", "b")],
    [piece(11, "earlier", "b"), piece(13, "!", "b")],
    [piece(14, "other", "c"), piece(15, "again", "b")],
    [piece(16, "", "b")],
    [
      {
        session_id: id,
        seq: 17,
        kind: "update",
        update: { sessionUpdate: "tool_call", toolCallId: "t" },
      },
      piece(18, "after tool", "b"),
    ],
  ] satisfies Envelope[][]) {
    for (const event of batch) state = applyEnvelope(state, event);
    const timeline = state.get(id) ?? [];
    assertEquals(derive(timeline), derive([...timeline]));
  }
});

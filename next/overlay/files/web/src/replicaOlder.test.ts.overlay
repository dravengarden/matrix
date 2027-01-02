import { expect, test } from "bun:test";
import type { Envelope } from "./protocol";
import { joinOlder, olderPage, type ReplicaOlder } from "./replicaOlder";

const event = (seq: number, kind = "tool_call"): Envelope => ({
  session_id: "a", seq, kind: "update", update: { sessionUpdate: kind, toolCallId: String(seq) },
}) as unknown as Envelope;
const run = (from: number, to: number, before: number | null = from): ReplicaOlder => ({
  events: Array.from({ length: to - from + 1 }, (_, at) => event(from + at)), before, reachedStart: before === null,
});

test("runs that share an event become one, and no hole is ever kept", () => {
  const joined = joinOlder(run(10, 20, 9), run(18, 30));
  expect([joined.events.length, joined.events[0]?.seq, joined.events.at(-1)?.seq, joined.before]).toEqual([21, 10, 30, 9]);
  expect(joinOlder(run(10, 20), run(22, 30)).events[0]?.seq).toBe(22);
  // The same numbers with other events are of another conversation.
  const other = { ...run(20, 30), events: run(20, 30).events.map((row) => event(row.seq, "plan")) };
  expect(joinOlder(run(10, 20), other).events[0]?.seq).toBe(20);
});

test("a page comes from the device only when the run holds all of it", () => {
  const held = run(1, 300, null);
  const near = olderPage(held, 290)!;
  expect([near.events.length, near.events.at(-1)?.seq, near.next_before_seq, near.reached_start]).toEqual([200, 289, 90, false]);
  const first = olderPage(held, 90)!;
  expect([first.events.length, first.next_before_seq, first.reached_start]).toEqual([89, null, true]);
  expect(olderPage(held, 301)).toBeNull();
  expect(olderPage(run(5, 9), 5)).toBeNull();
});

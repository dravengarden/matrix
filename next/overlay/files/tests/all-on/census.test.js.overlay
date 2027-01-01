import { test } from "bun:test";
import assert from "node:assert/strict";
import census from "./census.cjs";

const sent = [
  { s: "parent", text: "message" },
  { s: "parent", text: "INTERRUPT" },
  { s: "child", text: "Context: message. Current request: followup" },
];
const expected = [
  ["parent", "message"],
  ["child", "followup"],
];
const google = ["hello-google", "fail 429"];
const steer = [{ text: "guide-one" }];

test("linked history and stop signals are not extra deliveries", () => {
  assert.deepEqual(census(sent, expected, google, steer), {
    codex: 2,
    expected: 2,
    google,
    interrupts: 1,
    steers: 1,
  });
});

test("lost, duplicated, unexpected and misdirected prompts fail the rehearsal", () => {
  const extra = { s: "child", text: "unexpected" };
  for (const rows of [
    sent.slice(1),
    [...sent, { ...sent[0] }],
    [...sent, extra],
    [...sent.slice(1), { s: "other", text: "message" }],
  ]) {
    assert.throws(() => census(rows, expected, google, steer));
  }
  assert.throws(() => census(sent, expected, [...google, "must-wait"], steer));
  assert.throws(() => census(sent, expected, google, [...steer, ...steer]));
  assert.throws(() => census(sent, [...expected, ["child", "message"]], google, steer));
});

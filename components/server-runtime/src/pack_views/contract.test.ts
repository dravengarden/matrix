import { test } from "bun:test";
import { assert, assertEquals } from "../../../../tools/test-assert.ts";
import { decodeAnswer, decodeCommand, makeRatio, Refusal } from "./contract.generated.ts";

test("only the answer admits finite fractional fields", () => {
  const labels = ["shown"];
  for (const ratio of [0.125, -2.5, 0, 10]) {
    assertEquals(decodeAnswer({ labels, ratio }), { labels, ratio });
  }
  for (const ratio of [NaN, Infinity, -Infinity, "0.125", null]) {
    assert(makeRatio(ratio) instanceof Refusal);
    assert(decodeAnswer({ labels, ratio }) instanceof Refusal);
  }
  assert(decodeCommand({ nowMs: 0.1, facts: [] }) instanceof Refusal);
  assert(decodeCommand({ nowMs: 1, facts: [{ label: "a", ratio: 0.1 }] }) instanceof Refusal);
});

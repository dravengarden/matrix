/// <reference types="bun" />
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, decodeState, Refusal } from "../contract.generated.ts";
import { rank } from "../rules.ts";

const item = { family: 1, variant: 3, effort: 1, sameFamily: false };
const base = {
  tag: "reviewers", nowMs: 0, items: [item, { ...item, effort: 2 }],
  preferred: [], fallback: [{ family: 1, efforts: [2, 1] }],
};

function choose(raw: unknown): unknown {
  const input = decodeCommand(raw);
  return input instanceof Refusal ? input : rank(input);
}

test("reviewers keep pool order, models apply ordered effort preferences", () => {
  assertEquals(choose(base), { choice: 0 });
  const models = { ...base, tag: "models", context: [], contextFirst: true, avoidSame: false };
  assertEquals(choose(models), { choice: 1 });
  assertEquals(choose({ ...models, preferred: [{ family: 1, efforts: [1] }] }), { choice: 0 });
  assertEquals(choose({ ...base, items: [] }), { choice: null });
});

test("each priority row picks the first matching eligible position", () => {
  for (let count = 1; count <= 128; count++) {
    const items = Array.from({ length: count }, (_, i) => ({ ...item, variant: i }));
    const preferred = [count, count - 1, 0].map((variant) => ({ family: 1, variant, efforts: [] }));
    assertEquals(choose({ ...base, items, preferred }), { choice: count - 1 });
  }
});

test("closed commands and answers exclude authority, oversized lists and fractions", () => {
  for (const extra of [
    { nowMs: 0.5 }, { items: Array.from({length: 129}, () => item) },
    { items: [{...item, variant: 1.5}] }, { owner: "other" }, { effects: [] },
  ]) assert(choose({ ...base, ...extra }) instanceof Refusal);
  for (const choice of [-1, 128, 0.5, Infinity, "1"])
    assert(decodeState({choice}) instanceof Refusal);
});

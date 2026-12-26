/// <reference types="bun" />
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, decodeState, Refusal } from "../contract.generated.ts";
import { step } from "../rules.ts";

function apply(changes: unknown, expected = 3): unknown {
  const command = decodeCommand({ changes, expected_revision: expected, nowMs: 1 });
  const old = decodeState({ scope: "about", revision: 3, values: { machine_order: ["a"] } });
  if (old instanceof Refusal || command instanceof Refusal) return new Refusal();
  return step(old, command);
}

test("legacy fields, reset, both window orders and revision conflict", () => {
  const usage_windows = ["idn-12345678::auto::5h::W", "idn-abcdefgh::cpu::W::5h"];
  assertEquals(apply({ usage_windows }), {
    scope: "about", revision: 4, values: { machine_order: ["a"], usage_windows },
  });
  assertEquals(apply({ machine_order: [] }), {
    scope: "about", revision: 4, values: { machine_order: [] },
  });
  assert(apply({ usage_windows }, 2) instanceof Refusal);
  assert(apply({ usage_windows }, 3.5) instanceof Refusal);
});

test("closed, bounded patches with unique IDs and one window per identity", () => {
  for (const changes of [
    {}, { owner: "other" }, { retention_days: 1 }, { usage_order: null },
    { machine_order: ["a", "a"] }, { usage_top_bar_hidden: [""] },
    { usage_order: ["bad/"] }, { usage_order: ["x".repeat(129)] },
    { usage_order: Array.from({ length: 257 }, (_, i) => String(i)) },
    { usage_windows: ["idn-abcdefgh::a::5h::W", "idn-abcdefgh::b::W::5h"] },
    { usage_windows: ["idn-abcdefgi::auto::W::5h"] },
    { usage_windows: ["idn-12345678::::W::5h"] },
    { usage_windows: ["idn-12345678::auto::5h::5h"] },
  ]) assert(apply(changes) instanceof Refusal);
});

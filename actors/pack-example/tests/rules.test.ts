/// <reference types="bun" />
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeState, Refusal } from "../contract.generated.ts";
import { step } from "../rules.ts";

test("count starts at one and refuses overflow", () => {
  assertEquals(step(null), { count: 1 });
  const state = decodeState({ count: 100 });
  if (state instanceof Refusal) assert(false);
  else assert(step(state) instanceof Refusal);
});

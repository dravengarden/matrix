import { assert } from "../../tools/test-assert.ts";

/** Fail at the missing fixture, before testing facts about it. */
export function present<T>(value: T | undefined): T {
  assert(value !== undefined, "expected a fixture value");
  return value;
}

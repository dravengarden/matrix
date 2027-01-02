import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { lineWait } from "./lineWait.ts";

test("a line that still brings something is slow, only 25 s of silence offer a reload", () => {
  assertEquals(lineWait(0, 7_999, undefined), "short");
  assertEquals(lineWait(0, 8_000, undefined), "slow");
  assertEquals(lineWait(0, 24_999, undefined), "slow");
  assertEquals(lineWait(0, 25_000, undefined), "silent");
  assertEquals(lineWait(0, 120_000, 95_001), "slow");
  assertEquals(lineWait(0, 120_000, 95_000), "silent");
  // What came before this screen was there does not count against it.
  assertEquals(lineWait(100_000, 101_000, 5), "short");
});

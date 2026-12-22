import { test } from "bun:test";
import assert from "node:assert/strict";
import { formatProblem, parseFormats } from "./check-ledger-format.ts";

test("a_format_is_readable_in_the_base_before_it_is_written", () => {
  const f = (reader: number, writer: number) => ({ reader, writer });
  // The first declaration may only read.
  assert.equal(formatProblem(null, f(1, 0)), null);
  assert.match(formatProblem(null, f(1, 1)) ?? "", /release the reader first/);
  assert.equal(formatProblem(f(1, 0), f(1, 1)), null);
  assert.equal(formatProblem(f(1, 1), f(2, 1)), null);
  assert.match(
    formatProblem(f(1, 1), f(2, 2)) ?? "",
    /release the reader first/,
  );
  assert.match(formatProblem(f(1, 0), f(1, 2)) ?? "", /own reader/);
  for (const next of [f(1, 1), f(2, 0)]) {
    assert.match(formatProblem(f(2, 1), next) ?? "", /withdrawn/);
  }
});

test("the_declaration_is_closed", () => {
  assert.deepEqual(parseFormats('{"reader":1,"writer":0}'), {
    reader: 1,
    writer: 0,
  });
  for (const text of [
    "{}",
    '{"reader":1}',
    '{"reader":0,"writer":0}',
    '{"reader":1.5,"writer":0}',
    '{"reader":1,"writer":"0"}',
    '{"reader":1,"writer":0,"next":2}',
  ]) {
    assert.throws(() => parseFormats(text));
  }
});

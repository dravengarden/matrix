import { test } from "bun:test";
import { assert, assertEquals } from "../tools/test-assert.ts";
import {
  Refusal,
  decodeCommand,
  decodeCounts,
  decodeId,
  decodeLabel,
  decodeLabels,
  decodeSeq,
  decodeState,
  decodeTotal,
} from "./contract.generated.ts";

const state = {
  seq: 2,
  total: "100",
  enabled: true,
  color: "red",
  labels: ["ok", null],
  counts: { a: 1 },
};

test("closed objects are rebuilt, optional is distinct from null", () => {
  const result = decodeState(state);
  assertEquals(result, { ...state, total: 100n });
  assert(!(result instanceof Refusal));
  assert(result.labels !== state.labels && result.counts !== state.counts);
  assertEquals(decodeState({ ...state, note: null }), { ...state, total: 100n, note: null });
  for (const value of [
    { ...state, note: undefined },
    { ...state, extra: 1 },
    { ...state, color: "pink" },
    { ...state, enabled: 0 },
    { ...state, constructor: 1 },
    Object.create(state),
    null,
  ]) {
    assert(decodeState(value) instanceof Refusal);
  }
});

test("bounded scalars and collection elements", () => {
  assertEquals(decodeLabel("😀😀😀😀"), "😀😀😀😀");
  for (const v of ["abcde", "\ud800", "\udc00", 2]) assert(decodeLabel(v) instanceof Refusal);
  for (const v of ["", "0a", "abc", "a000000"]) assert(decodeId(v) instanceof Refusal);
  for (const v of [-1, 13, 1.1, Number.NaN, "2"]) assert(decodeSeq(v) instanceof Refusal);
  for (const v of [[null, null, null, null], [1], ["abcde"], {}])
    assert(decodeLabels(v) instanceof Refusal);
  for (const v of [
    { a: 1, b: 2, c: 3 },
    { a: 13 },
    { constructor: 1 },
    { ["__proto__"]: 1 },
    { ["a".repeat(201)]: 1 },
    [],
  ]) {
    assert(decodeCounts(v) instanceof Refusal);
  }
});

test("signed 64-bit decimal has one spelling", () => {
  for (const v of ["0", "-9223372036854775808", "9223372036854775807"])
    assertEquals(decodeTotal(v), BigInt(v));
  for (const v of [
    0,
    "-0",
    "+1",
    "1e2",
    "01",
    "1.0",
    "9223372036854775808",
    "-9223372036854775809",
  ]) {
    assert(decodeTotal(v) instanceof Refusal);
  }
});

test("union dispatch checks the selected variant", () => {
  const start = { tag: "start", id: "b01" };
  assertEquals(decodeCommand(start), start);
  for (const v of [
    { tag: "other" },
    { tag: "start" },
    { tag: "end", id: "a" },
    { tag: "end", extra: null },
  ]) {
    assert(decodeCommand(v) instanceof Refusal);
  }
});

import { expect, test } from "bun:test";
import { changeKept, decodeKept, type Kept, surplus } from "./replicaBudget";

const row = (at: number, more: Partial<Kept> = {}): Kept => ({ at, tail: 10, older: 0, ...more });

test("the least recently used sessions make room, read-back parts before any newest part", () => {
  const kept = { old: row(1, { older: 50 }), mid: row(2, { older: 50 }), now: row(3, { older: 50 }) };
  expect(surplus(kept, 3, 180)).toEqual({ whole: [], older: [] });
  expect(surplus(kept, 3, 100)).toEqual({ whole: [], older: ["old", "mid"] });
  expect(surplus(kept, 2, 1000)).toEqual({ whole: ["old"], older: [] });
});

test("only a stored tail makes a row, and a row of another shape counts as none", () => {
  expect(changeKept({}, new Map([["a", { at: 5 }]]))).toEqual({});
  expect(changeKept({ a: row(1) }, new Map([["a", { at: 5 }]]))).toEqual({ a: row(5) });
  expect(decodeKept({ a: row(1), b: { at: "x" }, c: null })).toEqual({ a: row(1) });
  expect(decodeKept([1])).toEqual({});
});

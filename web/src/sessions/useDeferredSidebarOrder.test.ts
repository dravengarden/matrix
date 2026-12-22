import { test } from "bun:test";
import assert from "node:assert/strict";
import { deferSidebarOrder } from "./useDeferredSidebarOrder";

test("defer a permutation without invalidating existing row identities, release the latest order", () => {
  const before = ["a", "b", "c"];
  assert.equal(deferSidebarOrder(before, ["b", "a", "c"], true), before);
  const latest = ["c", "b", "a"];
  assert.equal(deferSidebarOrder(before, latest, true), before);
  assert.equal(deferSidebarOrder(before, latest, false), latest);
  const structural = ["x", "b", "a"];
  assert.equal(deferSidebarOrder(before, structural, true), structural);
});

test("hold back sessions that arrive from elsewhere, not rows the user reveals", () => {
  const before = ["a", "b"];
  const arrived = (key: string) => key === "new";
  assert.equal(deferSidebarOrder(before, ["new", "b", "a"], true, arrived), before);
  const released = ["new", "a", "b"];
  assert.equal(deferSidebarOrder(before, released, false, arrived), released);
  const unfolded = ["new", "a", "child", "b"];
  assert.equal(deferSidebarOrder(before, unfolded, true, arrived), unfolded);
  const deleted = ["new", "a"];
  assert.equal(deferSidebarOrder(before, deleted, true, arrived), deleted);
});

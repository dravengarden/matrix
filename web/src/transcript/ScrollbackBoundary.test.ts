import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { canReleaseScrollbackBoundary, ScrollbackBoundary } from "./ScrollbackBoundary";

test("final 132px boundary stays reserved when a 52px page cannot replace its geometry", () => {
  // Before page: range 1000; after page, still with boundary: range 1052.
  assert.equal(canReleaseScrollbackBoundary(1652, 600, -1000, 132), false);
  assert.equal(canReleaseScrollbackBoundary(1652, 600, -920, 132), true);
  assert.equal(canReleaseScrollbackBoundary(1652, 600, 0, 132), true);
});

test("[ci-count] ScrollbackBoundary is memoized so streaming updates do not re-render ScrollbackLoadingSkeleton", () => {
  const memoType = ScrollbackBoundary as unknown as {
    $$typeof?: symbol;
    compare?: (prev: Record<string, unknown>, next: Record<string, unknown>) => boolean;
  };
  assert.equal(memoType.$$typeof, Symbol.for("react.memo"));
  assert.equal(typeof memoType.compare, "function");
  const base = {
    visible: true,
    reachedStart: false,
    height: 132,
    loading: false,
    failed: false,
    onRetry: () => {},
  };
  // A fresh onRetry closure while not failed must still bail out of re-rendering.
  assert.equal(memoType.compare!(base, { ...base, onRetry: () => {} }), true);
  assert.equal(memoType.compare!(base, { ...base, loading: true }), false);
  assert.equal(memoType.compare!(base, { ...base, failed: true, onRetry: () => {} }), false);
  const src = readFileSync(new URL("./ScrollbackBoundary.tsx", import.meta.url), "utf8");
  assert.match(src, /export const ScrollbackBoundary = memo\(/);
});

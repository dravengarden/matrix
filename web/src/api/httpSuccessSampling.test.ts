import { test } from "bun:test";
import assert from "node:assert/strict";
import { createSuccessSampler, SLOW_SUCCESS_MS, SUCCESS_WINDOW_MS } from "./httpSuccessSampling";

test("a_burst_of_ordinary_successes_records_once_per_route_and_window", () => {
  let now = 0;
  const sample = createSuccessSampler(() => now);
  const success = (route_class: string, duration_ms = 20, attempt = 1) =>
    sample({ route_class, duration_ms, attempt });
  let recorded = 0;
  for (let index = 0; index < 1_000; index += 1) {
    now += 100;
    if (success("session")) recorded += 1;
  }
  assert.equal(recorded, 1);
  assert.deepEqual(success("review"), { route_class: "review", duration_ms: 20, attempt: 1 });

  // Slow and retried successes are kept, and carry the count so far.
  assert.equal(success("session", SLOW_SUCCESS_MS)?.coalesced, 999);
  assert.equal(success("session"), null);
  assert.equal(success("session", 20, 2)?.coalesced, 1);

  // They do not postpone the next ordinary record.
  now = 100 + SUCCESS_WINDOW_MS;
  assert.deepEqual(success("session"), { route_class: "session", duration_ms: 20, attempt: 1 });
  assert.equal(success("session"), null);
});

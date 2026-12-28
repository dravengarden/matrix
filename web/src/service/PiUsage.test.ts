import { expect, test } from "bun:test";
import { piUsage } from "./PiUsage";

test("Pi shows inclusive input and preserves zero, missing and reported cost", () => {
  const usage = {
    total_tokens: 14, input_tokens: 12, output_tokens: 2, cached_input_tokens: 8,
    uncached_input_tokens: 4, cache_write_tokens: null, reasoning_tokens: 0,
  };
  expect(piUsage(usage, null)).toBe("Last turn tokens · 14 total · 12 in · 2 out · 8 cached · 0 reasoning · Cost not reported");
  expect(piUsage(usage, { cost: { amount: 0, currency: "USD" } })).toContain("USD 0");
  expect(piUsage(undefined, { cost: { amount: 0.00001, currency: "USD" } })).toContain("USD 0.00001");
  expect(piUsage(undefined, { cost: { amount: -1, currency: "USD" } })).toBe("Tokens not reported · Cost not reported");
});

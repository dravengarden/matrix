import assert from "node:assert/strict";
import { test } from "bun:test";
import { decodeSessionOptions, decodeTranscriptAsk, decodeTranscript, decodeNotice, Refusal } from "../crates/service/contract.generated.ts";

test("read wire bounds and exact fields", () => {
  const ask = { session: "n-a", after: 0, limit: 128 };
  assert.deepEqual(decodeTranscriptAsk(ask), ask);
  for (const limit of [0, 129, 1.5])
    assert.ok(decodeTranscriptAsk({ ...ask, limit }) instanceof Refusal);
  assert.ok(decodeTranscriptAsk({ ...ask, text: "" }) instanceof Refusal);
  const page = { first: 1, last: 1, events: [{ position: 1, prompt: "one", frame: " {} " }] };
  assert.deepEqual(decodeTranscript(page), page);
  assert.deepEqual(decodeNotice({}), {});
  assert.ok(decodeNotice({ session: "n-a", frame: "x" }) instanceof Refusal);
});

test("summary options stay bounded JSON", () => {
  const options = [{ id: "model", values: [null, true, 1, "🌱"] }];
  assert.deepEqual(decodeSessionOptions(options), options);
  for (const bad of [undefined, [undefined], "🌱".repeat(4096), NaN, 1n, new Date()])
    assert.ok(decodeSessionOptions(bad) instanceof Refusal);
});

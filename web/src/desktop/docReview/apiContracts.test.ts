import { test } from "bun:test";
import assert from "node:assert/strict";
import { fetchSpecIndex, fetchSpecFile, fetchSpecBlob, pinSpec } from "../../api/specReviewApi";
import {
  translateDocBlocks,
  clearDocTranslationCache,
  lookupDocTranslations,
  updateDocTranslationPreferences,
} from "../../api/docTranslationApi";

test("spec inspection clients use the Controller contract and pin only session metadata", async () => {
  const original = globalThis.fetch;
  const calls: [string, RequestInit | undefined][] = [];
  globalThis.fetch = (input, init) => {
    calls.push([String(input), init]);
    return Promise.resolve(Response.json({ ok: true }));
  };
  try {
    const signal = new AbortController().signal;
    await fetchSpecIndex("sess/a", signal);
    await fetchSpecFile("sess/a", "specs/中文 & file.md", signal);
    await fetchSpecBlob("sess/a", "a".repeat(40), signal);
    await pinSpec("sess/a", "chg-k9m2p4");
    assert.equal(calls[0]![0], "/api/sessions/sess%2Fa/specs");
    assert.equal(
      new URL(calls[1]![0], "https://fixture.test").searchParams.get("path"),
      "specs/中文 & file.md",
    );
    assert.equal(calls[2]![0], "/api/sessions/sess%2Fa/specs/blob/" + "a".repeat(40));
    assert.ok(
      calls.slice(0, 3).every(([, init]) => init?.cache === "no-store" && init.signal === signal),
    );
    assert.equal(calls[3]![0], "/api/sessions/sess%2Fa/specs/pin");
    assert.equal(calls[3]![1]?.method, "PUT");
    assert.deepEqual(JSON.parse(String(calls[3]![1]?.body)), { active_spec_id: "chg-k9m2p4" });
  } finally {
    globalThis.fetch = original;
  }
});

test("translation batches send exact canonical source and hashes, never abort dispatched work", async () => {
  const original = globalThis.fetch;
  const calls: [string, RequestInit | undefined][] = [];
  globalThis.fetch = (input, init) => {
    calls.push([String(input), init]);
    return Promise.resolve(Response.json({ provider_model: "fixture", results: [] }));
  };
  try {
    const blocks = [{ id: "b1", block_hash: "hash", en_markdown: "MUST preserve English" }];
    await translateDocBlocks(blocks);
    await clearDocTranslationCache("route");
    await lookupDocTranslations(blocks);
    assert.equal(calls[0]![0], "/api/doc-translation/blocks");
    assert.deepEqual(JSON.parse(String(calls[0]![1]?.body)), { target_lang: "zh-CN", blocks });
    assert.equal(calls[0]![1]?.signal, undefined);
    assert.equal(calls[1]![0], "/api/doc-translation/cache?route_hash=route");
    assert.equal(calls[1]![1]?.method, "DELETE");
    assert.equal(calls[2]![0], "/api/doc-translation/cached");
    assert.deepEqual(JSON.parse(String(calls[2]![1]?.body)), { target_lang: "zh-CN", blocks });
  } finally {
    globalThis.fetch = original;
  }
});

test("translation settings round-trip the Codex account and Machine choices", async () => {
  const original = globalThis.fetch;
  const calls: [string, RequestInit | undefined][] = [];
  globalThis.fetch = (input, init) => {
    calls.push([String(input), init]);
    const changes = JSON.parse(String(init?.body)).changes;
    return Promise.resolve(
      Response.json({
        status: "committed",
        preferences: { scope: "doc_translation", revision: 4, values: { ...changes } },
      }),
    );
  };
  try {
    const account = "11111111-1111-4111-8111-111111111111";
    const saved = await updateDocTranslationPreferences({
      datasetId: "dataset",
      expectedRevision: 3,
      changes: { account_id: account, machine_id: "ovh" },
    });
    const body = JSON.parse(String(calls[0]![1]?.body));
    assert.equal(body.scope, "doc_translation");
    assert.equal(body.expected_revision, 3);
    assert.deepEqual(body.changes, { account_id: account, machine_id: "ovh" });
    assert.equal(saved.preferences?.values.account_id, account);
    assert.equal(saved.preferences?.values.machine_id, "ovh");
    // Null restores the default account and automatic placement.
    await updateDocTranslationPreferences({
      datasetId: "dataset",
      expectedRevision: 4,
      changes: { account_id: null, machine_id: null },
    });
    assert.deepEqual(JSON.parse(String(calls[1]![1]?.body)).changes, {
      account_id: null,
      machine_id: null,
    });
  } finally {
    globalThis.fetch = original;
  }
});

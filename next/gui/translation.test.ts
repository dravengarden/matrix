import { expect, test } from "bun:test";
import { Origins } from "./origins.ts";
import { translationRequest } from "./translation.ts";
const view = {
  dataset: "example",
  revision: 0,
  values: {
    enabled: false,
    model_name: "fixture",
    default_mode: "en",
    target_lang: "zh-CN",
    reasoning_effort: "low",
  },
  route_hash: "sha256:fixture",
  daily_tokens_used: 0,
  daily_token_budget: 10,
  total_rows: 0,
  total_bytes: 0,
};
test("the reader cannot redirect credentials, select a different account or widen a cache clear", async () => {
  const on = { settings_translation: true };
  const call = async (path: string, init: RequestInit) => {
    expect(path).toBe("/v1/settings/translation");
    expect(init.method).toBeUndefined();
    return Response.json(view);
  };
  for (const changes of [
    { account_id: "b" },
    { model: "other" },
    { base_url: "https://example.test" },
    { provider: "codex" },
  ]) {
    const req = new Request("https://example.test/api/preferences", {
      method: "PUT",
      headers: { "x-cowboy-dataset": view.dataset },
      body: JSON.stringify({
        changes,
        scope: "doc_translation",
        operation: "one",
        expected_revision: 0,
      }),
    });
    expect((await translationRequest(req, "/api/preferences", on, call, {}))?.status).toBe(422);
  }
  const path = "/api/doc-translation/cache";
  const req = new Request("https://example.test" + path + "?route_hash=", { method: "DELETE" });
  expect(await translationRequest(req, path, {}, call, {})).toBeUndefined();
  expect((await translationRequest(req, path, on, call, {}))?.status).toBe(422);
});

test("enabling translation reports the missing confirmation without retrying", async () => {
  const path = "/api/preferences";
  const req = new Request("https://example.test" + path, {
    method: "PUT",
    headers: { "x-cowboy-dataset": view.dataset },
    body: JSON.stringify({
      changes: { enabled: true },
      scope: "doc_translation",
      operation: "one",
      expected_revision: 0,
    }),
  });
  let writes = 0;
  const response = await translationRequest(
    req,
    path,
    { settings_translation: true },
    async (_, init) => {
      if (init.method !== "PUT") return Response.json(view);
      writes++;
      return Response.json(view, { status: 428 });
    },
    {},
  );
  expect(response?.status).toBe(428);
  expect(await response?.json()).toEqual({ error: { code: "step_up_required" } });
  expect(writes).toBe(1);
});

test("only an explicit retry of a translation forwards its action ID", async () => {
  const body = {
    target_lang: "zh-CN",
    blocks: [{ id: "b1", block_hash: "abc", en_markdown: "Text" }],
  };
  const sent: unknown[] = [];
  const run = async (path: string, retry?: string, data: unknown = body) => {
    const request = new Request("https://example.test" + path, {
      method: "POST",
      headers: retry ? { "X-Matrix-Translation-Retry": retry } : {},
      body: JSON.stringify(data),
    });
    return translationRequest(
      request,
      path,
      { settings_translation: true },
      async (_, init) => {
        sent.push(JSON.parse(String(init.body)));
        return Response.json({ provider_model: "fixture", results: [] });
      },
      {},
    );
  };
  const path = "/api/doc-translation/blocks";
  await run(path);
  await run(path, "one");
  expect((await run("/api/doc-translation/cached", "one"))?.status).toBe(422);
  expect((await run(path, undefined, { ...body, retry: "one" }))?.status).toBe(422);
  expect(sent).toEqual([body, { ...body, retry: "one" }]);
});

test("a text goes with the sessions whose documents hold it", async () => {
  const origins = new Origins();
  await origins.observe(Response.json({ doc: { session_id: "n-a" }, text: "# Plan\n\n> Keep the\n> old words.\n\nShared" }));
  await origins.observe(Response.json({ encoding: "utf8", text: "Shared" }), "n-b");
  await origins.observe(Response.json({ text: "Lost" }, { status: 500 }), "n-b");
  await origins.observe(Response.json({ text: "Nobody's" }));
  const sent: unknown[] = [];
  const block = (id: string, en_markdown: string) => ({ id, block_hash: "h", en_markdown });
  const texts = ["Keep the\nold words.", "Shared", "Lost", "Nobody's"];
  const path = "/api/doc-translation/cached";
  await translationRequest(
    new Request("https://fixture.invalid" + path, {
      method: "POST",
      body: JSON.stringify({ target_lang: "zh-CN", blocks: texts.map((text, n) => block(String(n), text)) }),
    }),
    path,
    { settings_translation: true },
    (_path, init) => {
      sent.push(JSON.parse(String(init.body)));
      return Promise.resolve(Response.json({ provider_model: "m", results: [] }));
    },
    {},
    origins,
  );
  expect(sent).toMatchObject([
    { blocks: [{ sessions: ["n-a"] }, { sessions: ["n-b", "n-a"] }, { id: "2" }, { id: "3" }] },
  ]);
  expect(JSON.stringify(sent).match(/sessions/g)).toHaveLength(2);
  // Only the last documents stay known.
  for (let n = 0; n < 200; n++) origins.note("n-c", `Text ${String(n)}`);
  expect(origins.name({ blocks: [block("1", "Shared")] })).toEqual({ blocks: [block("1", "Shared")] });
});

import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { translationRequest } from "./translation.ts";
const view = {
  dataset: "example",
  revision: 0,
  values: { enabled: false, default_mode: "en" },
  destination: "provider.invalid",
};
const on = { settings_translation: true };
const documents = "/api/doc-translation/documents";
const id = "00112233445566778899aabbccddeeff";
type Call = (path: string, init: RequestInit) => Promise<Response>;
const ask = (method: string, target: string, call: Call, body?: unknown, choice: unknown = on) => {
  const url = "https://example.test" + target;
  const req = new Request(url, {
    method,
    headers: { "x-cowboy-dataset": view.dataset },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return translationRequest(req, new URL(url).pathname, choice, call, { user_id: "p" });
};
const never: Call = (path) => Promise.reject(new Error("asked " + path));
const change = (changes: unknown) => ({
  changes,
  scope: "doc_translation",
  operation: "one",
  expected_revision: 0,
});

test("nothing about the translator can be chosen or named by the page", async () => {
  const call: Call = (path, init) => {
    expect(path).toBe("/v1/settings/translation");
    expect(init.method).toBeUndefined();
    return Promise.resolve(Response.json(view));
  };
  for (const changes of [
    { account_id: "b" },
    { machine_id: "b" },
    { model: "other" },
    { base_url: "https://example.test" },
    { provider: "codex" },
    { reasoning_effort: "low" },
    { target_lang: "de" },
    { token: "x" },
    {},
  ])
    expect((await ask("PUT", "/api/preferences", call, change(changes)))?.status).toBe(422);
  const shown: unknown = await (await ask("GET", "/api/preferences/doc_translation", call))?.json();
  expect(shown).toMatchObject({
    preferences: { values: { enabled: false, default_mode: "en", base_url: null } },
    dataset: { user_id: "p", dataset_id: "example" },
  });
  // Not offered: every path stays with whoever answered it before.
  expect(await ask("GET", "/api/doc-translation/translator", never, undefined, {})).toBeUndefined();
  expect(await ask("POST", documents, never, {}, {})).toBeUndefined();
});

test("a change is sent once, and a missing confirmation is reported", async () => {
  const sent: unknown[] = [];
  const response = await ask(
    "PUT",
    "/api/preferences",
    (_, init) => {
      if (init.method !== "PUT") return Promise.resolve(Response.json(view));
      sent.push(readObject(init.body));
      return Promise.resolve(Response.json(view, { status: 428 }));
    },
    change({ enabled: true }),
  );
  expect(response?.status).toBe(428);
  expect(await response?.json()).toEqual({ error: { code: "step_up_required" } });
  expect(sent).toEqual([
    {
      dataset: "example",
      operation: "one",
      expected_revision: 0,
      values: { enabled: true, default_mode: "en" },
    },
  ]);
});

test("the old block route asks nobody and leaves the original", async () => {
  const status = await ask("GET", "/api/doc-translation/translator", never);
  expect(await status?.json()).toEqual({ plugin: null, connected: true });
  const cached = await ask("POST", "/api/doc-translation/cached", never, {});
  expect(await cached?.json()).toMatchObject({ results: [] });
  const blocks = await ask("POST", "/api/doc-translation/blocks", never, {});
  expect(blocks?.status).toBe(200);
  expect(await blocks?.json()).toMatchObject({
    degraded_reason: "translator_unavailable",
    results: [],
  });
});

const focus = { reader: "r-1", seq: 1, visible: [0], nearby: [] };
const whole = {
  library: "session:n-a",
  path: "n-plan.md",
  lineage: "reader",
  revision: 1,
  source: "Text",
  frontmatter: false,
  mode: "lazy",
  focus,
};

test("only requests of a known form go on", async () => {
  for (const [method, path, body] of [
    ["POST", "", { ...whole, address: "http://elsewhere" }],
    ["POST", "?owner=b", whole],
    ["GET", "", undefined],
    ["GET", `/${id}/events`, undefined],
    ["GET", `/${id}/events?reader=a&reader=b`, undefined],
    ["GET", `/${id}/usage?reader=a`, undefined],
    ["PUT", `/${id}/focus`, { ...focus, seq: "1" }],
    ["POST", `/${id}/retranslate`, { units: ["a"] }],
    ["DELETE", `/${id}`, undefined],
    ["PATCH", `/${id}?reader=a`, undefined],
  ] as const) {
    const answer = await ask(method, documents + path, never, body);
    expect([path, answer?.status]).toEqual([path, 422]);
  }
});

test("a stream goes through as it comes, and leaving names only the reader", async () => {
  const asked: string[] = [];
  let more: ReadableStreamDefaultController<Uint8Array> | undefined;
  const call: Call = (path, init) => {
    asked.push(`${String(init.method)} ${path}`);
    if (init.method === "DELETE") return Promise.resolve(new Response(null, { status: 204 }));
    const body = new ReadableStream<Uint8Array>({ start: (to) => void (more = to) });
    return Promise.resolve(new Response(body, { headers: { "content-type": "text/event-stream" } }));
  };
  const answer = await ask("GET", `${documents}/${id}/events?reader=r-1`, call);
  const reader = answer?.body?.getReader();
  for (const part of ["event: ready\n", "data: {}\n\n"]) {
    more?.enqueue(new TextEncoder().encode(part));
    expect(new TextDecoder().decode((await reader?.read())?.value)).toBe(part);
  }
  expect((await ask("DELETE", `${documents}/${id}?reader=r-1`, call))?.status).toBe(204);
  expect(asked).toEqual([
    `GET /v1/translation/documents/${id}/events?reader=r-1`,
    `DELETE /v1/translation/documents/${id}?reader=r-1`,
  ]);
});

test("a refusal keeps its status and nothing else, and is not repeated", async () => {
  for (const status of [404, 409, 422, 429, 502, 503]) {
    let asked = 0;
    const answer = await ask(
      "POST",
      documents,
      () => {
        asked++;
        return Promise.resolve(new Response("detail", { status }));
      },
      whole,
    );
    expect([answer?.status, answer?.body, asked]).toEqual([status, null, 1]);
  }
});

test("the page learns where the text goes, and what it cost when somebody knows", async () => {
  const usage = {
    destination: "provider.invalid",
    model_name: "model-1",
    day_micros: 20_000,
    day_limit_micros: 500_000,
    month_micros: 70_000,
    month_limit_micros: 3_000_000,
  };
  for (const [reply, spending] of [
    [() => Response.json(usage), usage],
    [() => Response.json({ ...usage, day_micros: "much" }), null],
    [() => new Response(null, { status: 503 }), null],
  ] as const) {
    const call: Call = (path) =>
      Promise.resolve(path === "/v1/translation/usage" ? reply() : Response.json(view));
    const stats: unknown = await (await ask("GET", "/api/doc-translation/stats", call))?.json();
    expect(stats).toMatchObject({ enabled: false, destination: "provider.invalid", spending });
  }
});

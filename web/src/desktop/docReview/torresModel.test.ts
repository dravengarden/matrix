import { test } from "bun:test";
import assert from "node:assert/strict";
import type { UnitState } from "../../vendor/torres/api";
import type { Row } from "../../vendor/torres/client";
import { segmentDocument } from "./blockSegmenter";
import { assignUnits, partResult, partsOf, TorresQueue } from "./torresModel";
import type { TranslationView } from "./translationModel";

const SOURCE =
  "# Title\n\n- First item\n\n  Second paragraph\n- `code`\n\n| Name | Use |\n| --- | --- |\n| Lease | Holds a job |\n";
const at = (text: string) => ({
  from: SOURCE.indexOf(text),
  to: SOURCE.indexOf(text) + text.length,
});
const PLAN = ["Title", "First item", "Second paragraph", "Name", "Use", "Lease", "Holds a job"].map(
  (text, index) => ({
    index,
    kind: "prose",
    linePrefix: text === "Second paragraph" ? "  " : "",
    key: text,
    ...at(text),
  }),
);
const { blocks } = await segmentDocument(SOURCE);

test("a block or cell is put together from the translator's finer units", () => {
  const parts = assignUnits(partsOf(blocks), PLAN);
  assert.deepEqual(
    parts.map(({ id, units }) => [id, units]),
    [
      ["b0", [0]],
      ["b1", [1, 2]],
      ["b3:0:0", [3]],
      ["b3:0:1", [4]],
      ["b3:1:0", [5]],
      ["b3:1:1", [6]],
    ],
  );
  const rows: Row[] = PLAN.map(() => ({ view: "source" }));
  const result = (part: number) => partResult(parts[part]!, SOURCE, PLAN, (i) => rows[i]!);
  assert.equal(result(1), undefined);
  rows[1] = { view: "current", text: "第一项" };
  assert.equal(result(1), undefined, "half a block is not a translation");
  rows[2] = { view: "provisional", text: "第二" };
  assert.equal(result(1)?.status, "draft");
  assert.equal(result(1)?.translated_md, "第一项\n\n第二");
  rows[2] = { view: "current", text: "第二段" };
  assert.equal(result(1)?.status, "verified");
  assert.equal(result(1)?.translated_md, "- 第一项\n\n  第二段");
  rows[1] = { view: "updating", text: "旧" };
  assert.equal(result(1)?.status, "updating");
  rows[2] = { view: "unverified", text: "错", reason: "numbers: missing 5" };
  assert.equal(result(1)?.status, "unverified");
  assert.equal(result(1)?.unverified_reason, "numbers: missing 5");
  rows[1] = { view: "failed", reason: "HTTP 503" };
  assert.equal(result(1)?.unverified_reason, "HTTP 503");
});

test("a unit across the edge of a block leaves that block in English", () => {
  const [title, list] = assignUnits(partsOf(blocks), [
    { from: 2, to: SOURCE.indexOf("Second") },
    { from: SOURCE.indexOf("Second"), to: SOURCE.indexOf("Second") + 16 },
  ]);
  for (const part of [title!, list!]) {
    assert.equal(part.split, true);
    assert.equal(partResult(part, SOURCE, [], () => ({ view: "source" }))?.status, "failed");
  }
});

/** A translator behind `fetch`, driven by the test. */
function translator(status = 200) {
  const calls: { method: string; path: string; body: Record<string, unknown> }[] = [];
  let stream: ReadableStreamDefaultController<Uint8Array> | undefined;
  const request = (async (input: string, init: RequestInit = {}) => {
    const method = init.method ?? "GET";
    calls.push({ method, path: input, body: init.body ? JSON.parse(String(init.body)) : {} });
    if (status !== 200) return new Response(null, { status });
    if (method === "POST" && !input.includes("retranslate"))
      return Response.json({ id: "p", units: PLAN, states: [], degraded: null });
    if (method !== "GET") return new Response(null, { status: 204 });
    return new Response(
      new ReadableStream<Uint8Array>({
        start(controller) {
          stream = controller;
        },
      }),
    );
  }) as typeof fetch;
  const send = (value: object) =>
    stream!.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(value)}\n\n`));
  const unit = (state: Partial<UnitState> & { index: number }) =>
    send({ type: "unit", revision: 1, unit: { generation: 0, status: "verified", ...state } });
  return { calls, request, send, unit, end: () => stream!.close() };
}
const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

async function opened(
  t: ReturnType<typeof translator>,
  offlineNoticeMs = 5_000,
  onRefused = () => {},
) {
  const views: TranslationView[] = [];
  const queue = new TorresQueue(
    { library: "doc:1", path: "a.md", text: SOURCE, frontmatter: true },
    blocks,
    (view) => views.push(view),
    { fetch: t.request, offlineNoticeMs, onRefused },
  );
  queue.update([1, 3], true, new Set(["3:0"]), 1);
  await settle();
  return { queue, view: () => views.at(-1)! };
}

test("the reader opens with the exact source, focuses its screen and streams results", async () => {
  const t = translator();
  const { queue, view } = await opened(t);
  assert.equal(t.calls[0]!.path, "/api/doc-translation/documents");
  assert.equal(t.calls[0]!.body.source, SOURCE);
  assert.equal(t.calls[0]!.body.mode, "progressive");
  t.send({ revision: 1, degraded: null });
  await new Promise((resolve) => setTimeout(resolve, 100));
  const focus = t.calls.find((call) => call.method === "PUT")!.body;
  assert.deepEqual(
    [focus.visible, focus.nearby],
    [
      [1, 2],
      [3, 4],
    ],
  );
  t.unit({ index: 0, translation: "标题" });
  t.unit({ index: 1, status: "translating" });
  t.send({ type: "delta", revision: 2, index: 1, generation: 0, text: "第一" });
  await settle();
  assert.equal(view().results.get("b0")?.translated_md, "# 标题");
  assert.equal(view().results.get("b1")?.status, "draft");
  t.send({ type: "degraded", revision: 3, reason: "budget" });
  await settle();
  assert.equal(view().degradedReason, "daily_budget_exceeded");
  queue.retry(1);
  await settle();
  assert.deepEqual(t.calls.at(-1)!.body, { units: [1, 2] });
  queue.update([1], false);
  await settle();
  assert.equal(t.calls.at(-1)!.method, "DELETE", "English only leaves the translator");
  assert.equal(view().results.get("b0")?.status, "verified");
  queue.dispose();
});

test("a lost connection is reported only when it lasts, a refusal at once", async () => {
  const t = translator();
  const lost = await opened(t, 20);
  t.send({ revision: 1, degraded: null });
  await settle();
  t.end();
  await settle();
  assert.equal(lost.view().degradedReason, null);
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(lost.view().degradedReason, "translator_offline");
  lost.queue.dispose();
  let refusals = 0;
  const refused = await opened(translator(409), 5_000, () => refusals++);
  assert.equal(refusals, 1, "the reader checks whether the translator is still there");
  assert.equal(refused.view().degradedReason, "translator_refused");
  refused.queue.dispose();
});

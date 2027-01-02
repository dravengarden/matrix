import { test } from "../../../../next/gui/fixture/time.ts";
import assert from "node:assert/strict";
import type { TranslationBlock, TranslationResponse } from "../../api/docTranslationApi";
import {
  admitResults,
  blockTranslatedQuote,
  lookupPages,
  TranslationQueue,
  translationUnits,
  allVerified,
  translationDegradedMessage,
  translationFailureReason,
  type TranslationView,
  type TranslationUnit,
} from "./translationModel";
import { segmentDocument } from "./blockSegmenter";

/** Waits past the queue's 40 ms timer. Pending promise callbacks run first, so
 * the queue arms its timer before this one and always fires first, however long
 * the machine stalls in between. */
const tick = async () => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
  await new Promise<void>((resolve) => setTimeout(resolve, 65));
};
const reply = (
  batch: readonly TranslationBlock[],
  status: "verified" | "unverified" = "verified",
): TranslationResponse => ({
  provider_model: "fixture",
  results: batch.map((b) => ({
    id: b.id,
    block_hash: b.block_hash,
    status,
    translated_md: "中文",
  })),
});
test("table cells are units in their logical row, opaque blocks never enter translation", async () => {
  const doc = await segmentDocument(
    "# Spec\n\nText.\n\n| A | B |\n| --- | --- |\n| C | D |\n\n```js\nfoo\n```",
  );
  const units = translationUnits(doc.blocks);
  assert.deepEqual(
    units.map((u) => u.id),
    ["b0", "b1", "b2:0:0", "b2:0:1", "b2:1:0", "b2:1:1"],
  );
  assert.equal(allVerified(units, new Map()), false);
  const result = new Map(reply(units).results.map((r) => [r.id, r]));
  assert.equal(allVerified(units, result), true);
  result.set(units[2]!.id, { ...result.get(units[2]!.id)!, status: "unverified" });
  assert.equal(allVerified(units, result), false);
});
test("viewport changes cancel only queued batches, enabled EN never calls, dispatched work completes", async () => {
  const units: TranslationUnit[] = [0, 1, 2].map((i) => ({
    id: String(i),
    block_hash: String(i),
    en_markdown: "a".repeat(4000),
    rowIndex: i,
  }));
  const calls: string[][] = [];
  const completions: (() => void)[] = [];
  let view: TranslationView | undefined;
  const queue = new TranslationQueue(
    units,
    (batch) => {
      calls.push(batch.map((b) => b.id));
      return new Promise((resolve) => completions.push(() => resolve(reply(batch))));
    },
    (next) => {
      view = next;
    },
  );
  try {
    queue.update([0, 1], false);
    await tick();
    assert.deepEqual(calls, []);
    queue.update([0, 1], true);
    await tick();
    assert.deepEqual(calls, [["0"]]);
    queue.update([2], true);
    completions.shift()!();
    await tick();
    assert.deepEqual(calls, [["0"], ["2"]]);
    assert.equal(view?.results.get("0")?.status, "verified");
    queue.dispose();
    completions.shift()!();
    await tick();
    assert.deepEqual(calls, [["0"], ["2"]]);
  } finally {
    queue.dispose();
  }
});
const unit = (index: number, en_markdown = "Text"): TranslationUnit => ({
  id: String(index),
  block_hash: String(index),
  en_markdown,
  rowIndex: index,
});

test("cached text of the whole document comes first and is never sent to the provider", async () => {
  const units = [0, 1, 2, 3].map((i) => unit(i));
  const lookups: string[][] = [];
  const calls: string[][] = [];
  const views: TranslationView[] = [];
  let answer: (() => void) | undefined;
  const queue = new TranslationQueue(
    units,
    async (batch) => {
      calls.push(batch.map((b) => b.id));
      return reply(batch);
    },
    (next) => views.push(next),
    (blocks) => {
      lookups.push(blocks.map((b) => b.id));
      assert.deepEqual(Object.keys(blocks[0]!).sort(), ["block_hash", "en_markdown", "id"]);
      return new Promise((resolve) => {
        answer = () => {
          const hits = reply(blocks.filter((b) => b.id !== "1"));
          hits.results[0]!.block_hash = "another source";
          resolve(hits);
        };
      });
    },
  );
  try {
    queue.update([2], false);
    await tick();
    assert.deepEqual(lookups, [], "English only asks for nothing");
    queue.update([2], true);
    await tick();
    assert.deepEqual(lookups, [["2", "0", "1", "3"]], "the viewport is looked up first");
    assert.deepEqual(calls, [], "the provider waits for the cache");
    answer!();
    await tick();
    // "2" came back for another source, so it is translated; "0" and "3" were
    // shown at once, and only then does unattended work take "1".
    assert.deepEqual([...views[0]!.results.keys()].sort(), ["0", "3"]);
    await tick();
    assert.deepEqual(calls, [["2"], ["1"]]);
    assert.equal(allVerified(units, views.at(-1)!.results), true);
  } finally {
    queue.dispose();
  }
});

test("a failed lookup translates as usual, in viewport priority order with a small first batch", async () => {
  const units = [0, 1, 2, 3].map((i) => unit(i, "word ".repeat(150)));
  const calls: string[][] = [];
  const failures: unknown[] = [];
  const queue = new TranslationQueue(
    units,
    async (batch) => {
      calls.push(batch.map((b) => b.id));
      return reply(batch);
    },
    () => {},
    () => Promise.reject(new Error("HTTP 404")),
    (error) => failures.push(error),
  );
  try {
    // Scrolling up: the row being read, then the nearest rows above it.
    queue.update([3, 2, 1], true);
    await tick();
    await tick();
    await tick();
    assert.deepEqual(calls, [["3"], ["2", "1", "0"].slice(0, 2), ["0"]]);
    assert.deepEqual(failures, [new Error("HTTP 404")]);
  } finally {
    queue.dispose();
  }
});

test("unattended work skips long documents and stops after a batch that failed as a whole", async () => {
  const run = async (units: TranslationUnit[], fail: boolean) => {
    const calls: string[][] = [];
    const queue = new TranslationQueue(
      units,
      async (batch) => {
        calls.push(batch.map((b) => b.id));
        if (fail) throw new Error("offline");
        return reply(batch);
      },
      () => {},
    );
    queue.update([0], true);
    await tick();
    await tick();
    await tick();
    queue.dispose();
    return calls;
  };
  assert.deepEqual(await run([unit(0), unit(1)], false), [["0"], ["1"]]);
  assert.deepEqual(await run([unit(0), unit(1)], true), [["0"]]);
  assert.deepEqual(await run([unit(0), unit(1, "word ".repeat(20_000))], false), [["0"]]);
});

test("lookup pages respect the Controller's unit and byte limits", () => {
  const many = lookupPages(Array.from({ length: 1100 }, (_, i) => unit(i)));
  assert.deepEqual(
    many.map((page) => page.length),
    [512, 512, 76],
  );
  const large = lookupPages([0, 1, 2].map((i) => unit(i, "字".repeat(30_000))));
  assert.deepEqual(
    large.map((page) => page.length),
    [2, 1],
  );
});

test("a row that may not change keeps its text until the reader settles", () => {
  const units = [unit(0), unit(1)];
  const next = new Map(reply(units).results.map((r) => [r.id, r]));
  const first = admitResults(units, new Map(), next, (row) => row !== 0);
  assert.deepEqual([...first.results.keys()], ["1"]);
  assert.deepEqual([first.changed, first.held], [true, true]);
  const waiting = admitResults(units, first.results, next, (row) => row !== 0);
  assert.equal(waiting.results, first.results, "waiting renders nothing again");
  assert.deepEqual([waiting.changed, waiting.held], [false, true]);
  const settled = admitResults(units, first.results, next, () => true);
  assert.equal(allVerified(units, settled.results), true);
  assert.equal(settled.held, false);
});

test("a note quotes only verified translations", async () => {
  const { blocks } = await segmentDocument("Some text.");
  const units = translationUnits(blocks);
  const results = (status: "verified" | "unverified") =>
    new Map(reply(units, status).results.map((r) => [r.id, r]));
  assert.equal(blockTranslatedQuote(blocks[0]!, results("verified")), "中文");
  assert.equal(blockTranslatedQuote(blocks[0]!, results("unverified")), undefined);
});

test("mismatched and unverified results stay non-verified; degraded retries are explicit", async () => {
  const units: TranslationUnit[] = [
    { id: "0", block_hash: "hash", en_markdown: "Text", rowIndex: 0 },
  ];
  let calls = 0,
    view: TranslationView | undefined;
  const queue = new TranslationQueue(
    units,
    async (batch) => {
      calls++;
      if (calls === 1)
        return { ...reply(batch), degraded_reason: "Quota unavailable", results: [] };
      if (calls === 2)
        return { ...reply(batch), results: [{ ...reply(batch).results[0]!, block_hash: "wrong" }] };
      return reply(batch, "unverified");
    },
    (next) => {
      view = next;
    },
  );
  try {
    queue.update([0], true);
    await tick();
    assert.equal(view?.degradedReason, "Quota unavailable");
    assert.equal(view?.results.get("0")?.status, "failed");
    await tick();
    assert.equal(calls, 1);
    queue.retry(0);
    await tick();
    assert.equal(view?.results.get("0")?.status, "failed");
    queue.retry(0);
    await tick();
    assert.equal(view?.results.get("0")?.status, "unverified");
    assert.equal(allVerified(units, view!.results), false);
  } finally {
    queue.dispose();
  }
});

test("every failed block names its reason and the degraded notice names the account", async () => {
  const units: TranslationUnit[] = [
    { id: "0", block_hash: "hash", en_markdown: "Text", rowIndex: 0 },
    { id: "1", block_hash: "hash1", en_markdown: "More", rowIndex: 1 },
  ];
  let calls = 0,
    view: TranslationView | undefined;
  const queue = new TranslationQueue(
    units,
    async (batch) => {
      calls++;
      if (calls === 1) throw new Error("Translation unavailable (HTTP 502)");
      if (calls === 2)
        return {
          provider_model: "codex/gpt-6-luna:low",
          results: batch.map((b) => ({
            id: b.id,
            block_hash: b.block_hash,
            status: "failed" as const,
            unverified_reason: "the Machine did not answer in time",
            failure_code: "upstream",
          })),
        };
      return {
        provider_model: "codex/gpt-6-luna:low",
        degraded_reason: "sign_in_required",
        degraded_message:
          "Codex account “OpenAI · Pika” must sign in again before it can translate",
        results: batch.map((b) => ({
          id: b.id,
          block_hash: b.block_hash,
          status: "failed" as const,
          failure_code: "sign_in_required",
        })),
      };
    },
    (next) => {
      view = next;
    },
  );
  try {
    queue.update([0], true);
    await tick();
    // An HTTP-level failure shows its status.
    assert.equal(
      translationFailureReason(view!.results.get("0")!),
      "Translation unavailable (HTTP 502)",
    );
    queue.retry(0);
    await tick();
    assert.equal(
      translationFailureReason(view!.results.get("0")!),
      "the Machine did not answer in time",
    );
    queue.retry(0);
    await tick();
    assert.equal(view?.degradedReason, "sign_in_required");
    // Without a server reason, the closed code still names the cause.
    assert.equal(
      translationFailureReason(view!.results.get("0")!),
      "The Codex translation account must sign in again",
    );
    assert.equal(
      translationDegradedMessage(view!.degradedReason!, view!.degradedMessage),
      "Codex account “OpenAI · Pika” must sign in again before it can translate.",
    );
    queue.retry(0);
    assert.equal(view?.degradedMessage, null, "an explicit retry clears the notice");
  } finally {
    queue.dispose();
  }
});

test("every closed degraded code has reader text and the retired Codex refresh advice is gone", () => {
  for (const code of [
    "sign_in_required",
    "account_unavailable",
    "machine_update_required",
    "machine_unavailable",
    "machine_not_allowed",
    "missing_api_key",
    "invalid_api_key",
    "daily_budget_exceeded",
  ]) {
    const text = translationDegradedMessage(code);
    assert.notEqual(text, code, code);
    assert.ok(!text.includes("resume a Codex session"), code);
  }
  assert.equal(translationDegradedMessage("auth_refresh_required"), "auth_refresh_required");
});

test("explicit retries never authorize adjacent viewport work", async () => {
  const units = ["first", "second"].map((id, rowIndex) => ({
    id,
    rowIndex,
    block_hash: id,
    en_markdown: id,
  }));
  const seen: Array<[string[], string | undefined]> = [];
  const queue = new TranslationQueue(
    units,
    async (batch, _lang?: string, retry?: string) => {
      seen.push([batch.map((b) => b.id), retry]);
      return { ...reply(batch), results: [] };
    },
    () => {},
  );
  try {
    queue.update([0], true);
    await tick();
    queue.retry(0);
    queue.update([0, 1], true);
    await tick();
    await tick();
    assert.deepEqual(
      seen.map(([ids]) => ids),
      [["first"], ["first"], ["second"]],
    );
    assert.equal(seen[0]![1], undefined);
    assert.ok(seen[1]![1]);
    assert.equal(seen[2]![1], undefined);
  } finally {
    queue.dispose();
  }
});

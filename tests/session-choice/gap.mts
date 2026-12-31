import assert from "node:assert/strict";
import { setTimeout as pause } from "node:timers/promises";
import type { BrowserContext, Page } from "playwright";

type Json = Readonly<Record<string, unknown>>;
type Harness = {
  open(provider: string): Promise<Page>;
  type(text: string): Promise<void>;
  send(): Promise<void>;
  arrived(): Json[];
  accepted(): readonly { text: string; operation: string }[];
  watching(): boolean;
  cut(value: boolean): void;
};

// Read the original composer numbers, including the second write that can
// still be waiting for the first before it reaches the delivery journal.
export async function pending(page: Page) {
  return page.evaluate(async () => {
    const open = indexedDB.open("shared-utils-sync");
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => reject(open.error);
    });
    try {
      const read = db.transaction("clients").objectStore("clients").getAll();
      return await new Promise<{ text: string; operation: string }[]>((resolve, reject) => {
        read.onerror = () => reject(read.error);
        read.onsuccess = () =>
          resolve(
            read.result.flatMap((client) =>
              (client.pending ?? [])
                .filter((p: { name: string }) =>
                  ["submitPrompt", "addQueue", "frontQueue"].includes(p.name),
                )
                .map((p: { id: string; args: { row: { text: string } } }) => ({
                  text: p.args.row.text,
                  operation: p.id,
                })),
            ),
          );
      });
    } finally {
      db.close();
    }
  });
}

// Keep both sides of the 25-second failure, offline reload and the long cut.
export const gaps = [
  { provider: "antigravity", lead: 3, away: 30, reload: true },
  { provider: "claude-code", lead: 3, away: 30, reload: false },
  { provider: "claude-code", lead: 3, away: 30, reload: true },
  { provider: "codex", lead: 1, away: 5, reload: false },
  { provider: "codex", lead: 1, away: 5, reload: true },
  { provider: "codex", lead: 3, away: 30, reload: false },
  { provider: "codex", lead: 3, away: 30, reload: true },
  { provider: "codex", lead: 8, away: 180, reload: false },
].map((row) => ({
  ...row,
  name: ["gap", row.provider, row.lead, row.away, row.reload ? "reload" : "open"].join("-"),
}));

export async function gap(
  context: BrowserContext,
  h: Harness,
  provider: string,
  lead: number,
  away: number,
  reload: boolean,
): Promise<void> {
  // Observe even requests rejected by the browser before reaching the server.
  const attempts: Json[] = [];
  await context.exposeFunction("gapPost", (q: Json) => attempts.push(q));
  await context.addInitScript(() => {
    const send = window.fetch.bind(window);
    window.fetch = (input, init) => {
      if (typeof init?.body === "string" && String(input).endsWith("/v1/commands")) {
        const q = JSON.parse(init.body);
        if (q.tag === "prompt")
          void Reflect.get(
            window,
            "gapPost",
          )({ ...q, mark: new Headers(init.headers).get("matrix-ledger") });
      }
      return send(input, init);
    };
  });
  const page = await h.open(provider);
  const texts = ["first gap", "second gap"];
  const shown = (text: string) =>
    page.getByText(text, { exact: true }).filter({ visible: true }).first();
  const waiting = async () => {
    for (const text of texts) await shown(text).waitFor({ timeout: 5000 });
    const body = await page.locator("body").innerText();
    assert.match(body, /Sending|Waiting|Offline|Connecting|Delivery not confirmed/i);
    assert.doesNotMatch(body, /did not arrive|nothing was sent|retry send|hold unconfirmed/i);
  };
  await h.type(texts[0]!);
  // Do not close the watch. The stream still looks connected at Send.
  h.cut(true);
  await context.setOffline(true);
  const cut = Date.now();
  await page.waitForFunction(() => !navigator.onLine);
  await pause(Math.max(0, cut + lead * 1000 - Date.now()));
  assert(h.watching());
  const pressed = Date.now();
  await h.send();
  await shown(texts[0]!).waitFor({ timeout: 4000 });
  // Wait for the first POST, not just the optimistic bubble. A phone can
  // still be clearing the previous editor while that bubble says Saving.
  for (let i = 0; i < 40 && !attempts.length; i++) await pause(50);
  assert.equal(attempts[0]?.["text"], texts[0], "missed the immediate offline POST");
  await h.type(texts[1]!);
  await h.send();
  await waiting();
  // The optimistic row is visible while the client still says Saving.
  // Observe the committed pair before testing a reload of waiting messages.
  let original = await pending(page);
  for (let i = 0; i < 40 && original.length < 2; i++) {
    await pause(50);
    original = await pending(page);
  }
  console.log("cut", provider, pressed - cut, away, reload, original, attempts.length);
  assert.deepEqual(
    original.map((q) => q.text),
    texts,
  );
  assert.equal(new Set(original.map((q) => q.operation)).size, 2);
  assert.equal(h.arrived().length, 0);
  if (reload) {
    await page.reload({ waitUntil: "commit" });
    await waiting();
    assert.deepEqual(await pending(page), original);
  }
  if (away >= 30) {
    await pause(Math.max(0, pressed + 26000 - Date.now()));
    await waiting();
  }
  await pause(Math.max(0, pressed + away * 1000 - Date.now()));
  await waiting();
  assert.deepEqual(await pending(page), original);
  assert.equal(h.arrived().length, 0);
  const back = Date.now();
  h.cut(false);
  await context.setOffline(false);
  for (let i = 0; i < 450 && h.accepted().length < 2; i++) await pause(100);
  await pause(2000);
  assert.deepEqual(h.accepted(), original);
  const expected = original.map((row) => ({ tag: "prompt", session: "n-second", pause_mark: "0".repeat(64), ...row }));
  // Every request, even a late copy, must be exactly the original command.
  for (const { mark, ...q } of attempts) {
    assert.equal(mark, "a".repeat(24));
    assert.deepEqual(
      q,
      expected.find((row) => row.operation === q["operation"]),
    );
  }
  for (const q of h.arrived())
    assert.deepEqual(
      q,
      expected.find((row) => row.operation === q["operation"]),
    );
  for (let i = 0; i < 100 && (await pending(page)).length; i++) await pause(100);
  assert.deepEqual(await pending(page), []);
  console.log(
    "returned",
    back - pressed,
    "ms, attempts",
    attempts.length,
    "POSTs at service",
    h.arrived().length,
    "accepted",
    h.accepted().map((q) => q.operation),
  );
}

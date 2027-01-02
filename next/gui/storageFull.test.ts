import { readObject, objects } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { record } from "../crates/service/contract.generated.ts";
import { Delivery, type Entry, type SlowMessage } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
import { Matrix } from "./line.ts";
import { submitKey } from "./reviewSubmit.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-full", mark = "a".repeat(24), number = "c-one";
const summary = { title: "t", created_ms: 1, changed_ms: 1, activity: "idle", approvals: 0, questions: 0,
  queued: 0, last: 0, session, provider: "codex", start: { tag: "ready" } };
const rule = "not accepted: storage is almost full, keep the text and send it again when there is room";
const reply = (body: unknown, status = 200): Response =>
  Response.json(body, { status, headers: { "matrix-ledger": mark } });
const until = async (done: () => boolean): Promise<void> => {
  for (let n = 0; !done(); n++) {
    if (n > 2000) throw new Error("timed out");
    await sleep(1);
  }
};

for (const files of [0, 1]) for (const reloads of ["same page", "second tab", "reload"])
  test(`a prompt refused for lack of space arrives once with its number, ${reloads}, files ${files}`, async () => {
    const content = (files !== 0 && !Number.isNaN(files)) ? [{ type: "resource", resource: { uri: "attachment:///one.txt", mimeType: "text/plain", text: "one" } }] : [];
    const kept = new Map<string, string>();
    const receipts = {
      getItem: (key: string) => kept.get(key) ?? null,
      setItem: (key: string, value: string) => { kept.set(key, value); },
      removeItem: (key: string) => { kept.delete(key); },
    };
    // As the browser's journal does with its first entry.
    class Browser extends Memory {
      override async add(row: Entry): Promise<void> {
        await super.add(row);
        if (row.path === "/v1/commands") kept.set(submitKey(session, number), "1");
      }
    }
    const journal = new Browser(), lock = locks();
    let full = true;
    let refused = 0;
    const stored = new Set<string>();
    const accepted: Json[] = [];
    const service = async (path: string, init: RequestInit): Promise<Response> => {
      if (init.method === "PUT") {
        if (full) { refused++; return new Response(rule, { status: 507, headers: { "matrix-ledger": mark } }); }
        const digest = path.split("/").at(-1) ?? "";
        stored.add(digest);
        return reply({ digest, bytes: 3, media: new Headers(init.headers).get("content-type") });
      }
      const body: unknown = readObject(init.body);
      if (!record(body)) throw new Error("fixture");
      const known = accepted.find((p) => p["operation"] === body["operation"]);
      switch (body["tag"]) {
        case "list": return reply({ tag: "listing", sessions: [summary] });
        case "history": return reply({ tag: "record", summary, items: [] });
        case "lookup": return known != null ? reply({ tag: "accepted", session, operation: number })
          : reply({ tag: "error", field: "operation", rule: "never accepted", value: "" }, 409);
        case "prompt":
          if (known != null) expect(body).toEqual(known);
          else if (full) { refused++; return reply({ tag: "error", field: "operation", rule, value: "" }, 507); }
          else accepted.push(body);
          return reply({ tag: "accepted", session, operation: body["operation"] });
        default: return reply({ events: [], first: 0, last: 0 });
      }
    };
    const page = async () => {
      const at = { live: true, said: new Array<string>(), results: objects([]) };
      const out = new Delivery("me", mark, journal, service, () => at.live, (t) => at.said.push(t), lock,
        () => sleep(1), 5);
      out.onSlow = (_: string, item?: SlowMessage) => { if (item != null) at.said.push(item.reason); };
      const line = new Matrix(new Service((path, init) => out.call(path, init)), receipts, 1);
      line.ledger = () => mark;
      await line.connect((m) => { if (at.live) at.results.push(m); }, { uploads: true });
      await line.changed(session);
      await out.resume();
      // The composer keeps the row until its number is answered and replays it.
      const sending = line.receive({ type: "submit", session_id: session, cmid: number, text: "  words\n", content });
      return { at, sending };
    };
    const first = await page();
    await until(() => refused > 2 && first.at.said.length > 0);
    expect(first.at.said).toContain("Storage is full. Sending will continue when there is room.");
    expect(first.at.results.filter((m) => m["outcome"] === "rejected")).toEqual([]);
    const pages = [first];
    if (reloads !== "same page") {
      if (reloads === "reload") first.at.live = false;
      const before = refused;
      pages.push(await page());
      await until(() => refused > before + 2);
    }
    expect(accepted).toEqual([]);
    full = false;
    await Promise.all(pages.filter((p) => p.at.live).map((p) => p.sending));
    expect(accepted).toHaveLength(1);
    expect(accepted[0]).toMatchObject({ tag: "prompt", operation: number, session, text: "  words\n" });
    expect(objects(accepted[0]?.["content"] ?? []).length).toBe(files);
    expect(stored.size).toBe(files);
    await until(() => journal.rows.length === 0);
    for (const { at } of pages) at.live = false;
  });

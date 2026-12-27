import { test, expect } from "bun:test";
import {
  decodeRecordPage,
  Refusal,
} from "../crates/service/contract.generated.ts";
import { command } from "./api.ts";
import {
  confirmed,
  description,
  forget,
  remember,
  restore,
  writeRequest,
  type Write,
} from "./pending.ts";

class BrowserStore {
  readonly data = new Map<string, string>();
  get length(): number {
    return this.data.size;
  }
  key(i: number): string | null {
    return [...this.data.keys()][i] ?? null;
  }
  setItem(k: string, v: string): void {
    this.data.set(k, v);
  }
  getItem(k: string): string | null {
    return this.data.get(k) ?? null;
  }
  removeItem(k: string): void {
    this.data.delete(k);
  }
}

function change(raw: unknown): Write {
  const q = writeRequest(raw);
  if (q === undefined) throw new Error("Invalid test change");
  return q;
}
const prompt = change({
  tag: "prompt",
  session: "s",
  operation: "a",
  text: "BBB\n🦀",
});
const resume = change({ tag: "resume", session: "s", operation: "b" });

test("a dropped request or answer survives reload until an explicit exact repeat", async () => {
  for (const q of [
    prompt,
    resume,
    change({
      tag: "end_worker",
      session: "s",
      operation: "c",
      attempt_id: "target",
    }),
  ]) {
    const store = new BrowserStore();
    const writes: unknown[] = [];
    const proxy = async (_: string, init: RequestInit) => {
      writes.push(init.body);
      if (writes.length === 1) return new Response(null, { status: 502 });
      return Response.json({
        tag: "accepted",
        session: q.session,
        operation: q.operation,
      });
    };
    remember(store, "one", q);
    await expect(command(q, proxy)).rejects.toThrow();
    const [saved] = restore(store, "one");
    if (saved === undefined) throw new Error("Missing saved text");
    expect(saved).toEqual(q);
    expect(writes).toHaveLength(1);
    await command(saved, proxy);
    expect(writes).toEqual([JSON.stringify(q), JSON.stringify(q)]);
    forget(store, "one", saved);
    expect(restore(store, "one")).toEqual([]);
  }
});
test("independent controls cannot overwrite an unconfirmed prompt", () => {
  const store = new BrowserStore();
  remember(store, "one", prompt);
  for (const q of [
    resume,
    change({ tag: "stop", prompt: "p", session: "s", operation: "c" }),
    change({
      tag: "approve",
      session: "s",
      operation: "d",
      epoch: 1,
      sequence: 2,
      request: "req",
      option: "yes",
    }),
  ]) {
    remember(store, "one", q);
    expect(restore(store, "one")).toHaveLength(2);
    forget(store, "one", q);
  }
  expect(restore(store, "one")).toEqual([prompt]);
  expect(description(prompt)).toBe("BBB\n🦀");
});
test("only matching history resolves a prompt and history alone never resolves Resume", () => {
  for (const [session, id, text, ok] of [
    ["s", "a", "BBB\n🦀", true],
    ["other", "a", "BBB\n🦀", false],
    ["s", "a", "different", false],
    ["s", "other", "BBB\n🦀", false],
  ]) {
    const page = decodeRecordPage({
      tag: "record",
      summary: { session, provider: "fixture", start: { tag: "ready" } },
      items: [{ prompt: id, text, state: { tag: "running" } }],
    });
    if (page instanceof Refusal) throw new Error("Invalid test record");
    expect<unknown>(confirmed(page, prompt)).toBe(ok);
    expect(confirmed(page, resume)).toBe(false);
  }
});
test("damaged storage and read commands are never retry candidates", () => {
  const store = new BrowserStore();
  remember(store, "one", prompt);
  const key = store.key(0);
  if (key === null) throw new Error("missing key");
  for (const raw of [
    "{",
    JSON.stringify(resume),
    JSON.stringify({ tag: "lookup", session: "s", operation: "a" }),
  ]) {
    store.setItem(key, raw);
    expect(restore(store, "one")).toEqual([]);
  }
});

test("End anyway names the risk and keeps the exact stop reference", () => {
  const store = new BrowserStore();
  const q = change({
    tag: "end_anyway",
    session: "n-a",
    operation: "review",
    end_id: "end:n-a:1",
  });
  remember(store, "one", q);
  expect(restore(store, "one")).toEqual([q]);
  expect(description(q)).toContain("may still be running");
  expect(description(q)).toContain("will not be resent");
});

test("unconfirmed changes cannot cross owners or inherit unscoped entries", () => {
  const store = new BrowserStore();
  store.setItem("matrix.pending.v1.a", JSON.stringify(prompt));
  expect(restore(store, "one")).toEqual([]);
  remember(store, "one.two", prompt);
  expect(restore(store, "one")).toEqual([]);
  forget(store, "one", prompt);
  expect(restore(store, "one.two")).toEqual([prompt]);
  expect(store.length).toBe(2);
});

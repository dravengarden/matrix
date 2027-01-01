// The companion over its socket, with the SDK and the provider's real client.
import assert from "node:assert/strict";
import { chmod, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, test } from "node:test";
import { setTimeout as pause } from "node:timers/promises";
import type { UnitState } from "torres/api";
import { decodeReaderDocument, Refusal } from "../crates/service/preferences/contract.generated.ts";
import { type Fake, fakeOpenai } from "./fake-openai.ts";
import { weight } from "./documents.ts";
import { Sdk } from "./sdk.ts";
import { companion, type Companion } from "./server.ts";
import { readKey, readSettings, type Settings } from "./settings.ts";

const [A, B] = ["a".repeat(64), "b".repeat(64)];
const [LIBRARY, OTHER] = ["1".repeat(64), "2".repeat(64)];
const KEY = "sk-stand-in-0123456789";
const TIMES = { gather: 20, leave: 400, look: 150, beat: 50 };
const MARKDOWN = [
  "# Retry policy", "The worker retries `fetch()` 3 times, see [the guide](https://example.test/a?b=1).",
  "```ts\nconst limit = 30;\n```", "> Wait 250 ms before the next attempt.",
  "| Name | Value |\n|---|---|\n| Delivery | 42 seconds |", "- Keep the `worker_id` of every attempt.",
].join("\n\n");

let dir = "", socket = "", lines: string[] = [], fake: Fake, settings: Settings, running: Companion | undefined;
async function start(wiki?: string, key: string | undefined = KEY, most?: number): Promise<void> {
  const made = companion(settings, key, wiki, (line) => lines.push(line), TIMES, most);
  running = made;
  await rm(socket, { force: true });
  await new Promise<void>((ready) => made.server.listen({ path: socket }, ready));
}
async function stop(): Promise<void> {
  await running?.close();
  running = undefined;
}
beforeEach(async () => {
  dir = await mkdtemp(join(tmpdir(), "translator-"));
  socket = join(dir, "s");
  lines = [];
  fake = await fakeOpenai();
  settings = {
    provider: fake.url, model: "stand-in", price: { input: 0.1, cachedInput: 0.01, cacheWrite: 0.125, output: 0.5 },
    limits: { dailyUsd: 0.5, monthlyUsd: 3 }, concurrency: 2, database: join(dir, "db"), spending: join(dir, "spent"), max_database_mb: 64,
    api_key_file: join(dir, "key"), wiki: null,
  };
  await writeFile(settings.spending, "");
});
afterEach(async () => {
  await stop();
  fake.close();
  await rm(dir, { recursive: true, force: true });
});

interface Answer { readonly code: number; readonly text: string }
function ask(method: string, path: string, value?: unknown, owner = A, headers: Record<string, string> = {}): Promise<Answer> {
  return new Promise((done, failed) => {
    const asked = request({ socketPath: socket, method, path, headers: {
      "x-torres-owner": owner, "x-destination": new URL(settings.provider).host, ...headers } }, (reply) => {
      let text = "";
      reply.setEncoding("utf8").on("data", (part: string) => (text += part));
      reply.on("end", () => { done({ code: reply.statusCode ?? 0, text }); });
    });
    asked.on("error", failed);
    asked.end(value === undefined ? undefined : JSON.stringify(value));
  });
}
const sent = (source: string, more: object = {}) => ({
  library: LIBRARY, path: "p", lineage: "reader", revision: 1, source, mode: "progressive",
  focus: { reader: "r", seq: 1, visible: [0, 1], nearby: [2] }, ...more,
});
interface Opened { id: string; units: { index: number; from: number; to: number; key: string }[]; states: UnitState[]; degraded: string | null }
async function open(source = MARKDOWN, more: object = {}, owner = A): Promise<Opened> {
  const { code, text } = await ask("POST", "/v1/translations", sent(source, more), owner);
  assert.equal(code, 200, text);
  return JSON.parse(text) as Opened;
}
/** What a reader knows, kept like the page keeps it. */
class Reader {
  readonly states = new Map<number, UnitState>();
  readonly events: { name: string; data: Record<string, unknown> }[] = [];
  bytes = 0;
  complete = false;
  degraded: unknown = null;
  ended = false;
  code = 0;
  readonly leave: () => void;
  /** Nothing is taken from the line before this. */
  constructor(id: string, owner = A, from?: Promise<void>) {
    const asked = request({ socketPath: socket, path: `/v1/translations/${id}/events?reader=r`, headers: { "x-torres-owner": owner } }, (reply) => {
      this.code = reply.statusCode ?? 0;
      let held = "";
      reply.setEncoding("utf8");
      const take = (part: string): void => {
        this.bytes += part.length;
        held += part;
        for (let at = held.indexOf("\n\n"); at >= 0; at = held.indexOf("\n\n")) {
          this.#take(held.slice(0, at));
          held = held.slice(at + 2);
        }
      };
      void (from ?? Promise.resolve()).then(() => reply.on("data", take));
      reply.on("close", () => (this.ended = true));
    });
    asked.on("error", () => (this.ended = true));
    asked.end();
    this.leave = () => asked.destroy();
  }
  #take(text: string): void {
    const [, name, raw] = /^event: (\w+)\ndata: (.*)$/.exec(text) ?? [];
    if (name === undefined || raw === undefined) return;
    const data = JSON.parse(raw) as Record<string, unknown>;
    this.events.push({ name, data });
    if (name === "unit") this.states.set((data["unit"] as UnitState).index, data["unit"] as UnitState);
    if (name === "delta") {
      const state = this.states.get(Number(data["index"]));
      assert.equal(state?.status, "translating");
      assert.equal(state.generation, data["generation"]);
      state.draft = (state.draft ?? "") + String(data["text"]);
    }
    if (name === "degraded") this.degraded = data["reason"];
    if (name === "ready") this.degraded = data["degraded"];
    if (name === "idle") this.complete = data["complete"] === true;
  }
}
async function until(what: string, found: () => boolean): Promise<void> {
  for (const end = Date.now() + 5000; !found(); await pause(5)) assert(Date.now() < end, `timeout: ${what}`);
}
async function finished(id: string, owner = A): Promise<Reader> {
  const reader = new Reader(id, owner);
  await until("a complete document", () => reader.complete);
  return reader;
}

test("a document arrives block by block, with code, links and numbers as they were", async () => {
  await start();
  const { id, units } = await open();
  const reader = await finished(id);
  assert.equal(reader.states.size, units.length);
  for (const { index, from, to } of units) {
    const state = reader.states.get(index);
    assert.equal(state?.status, "verified");
    assert.equal(state.translation, `译文：${MARKDOWN.slice(from, to)}`);
  }
  assert(units.every(({ from, to }) => !MARKDOWN.slice(from, to).includes("const limit")), "code is no block");
  assert(!fake.asked.some(({ blocks }) => blocks.join().includes("const limit")));
  assert(fake.asked.every(({ store, key }) => store === false && key === `Bearer ${KEY}`), "the provider keeps nothing");
  assert.deepEqual(fake.asked[0]?.blocks, units.slice(0, 3).map(({ from, to }) => MARKDOWN.slice(from, to)), "the screen comes first");
});

test("a changed number is never shown as checked", async () => {
  fake.edit = (source) => source.replace("250", "300");
  await start();
  const { id } = await open();
  const states = [...(await finished(id)).states.values()];
  assert.equal(states.filter(({ status }) => status === "unverified").length, 1);
});

test("what is stored comes with the first answer, also after a restart, and is not asked again", async () => {
  await start();
  await finished((await open()).id);
  const asked = fake.asked.length;
  await stop();
  await start();
  const again = await open(MARKDOWN, { focus: { reader: "r", seq: 1, visible: [1], nearby: [0] } });
  assert.deepEqual(again.states.map(({ index, status }) => [index, status]), [[1, "verified"], [0, "verified"]]);
  const reader = await finished(again.id);
  assert.equal(reader.events.filter(({ name, data }) => name === "unit" && (data["unit"] as UnitState).index === 1).length, 0, "not sent twice");
  assert.equal(fake.asked.length, asked);
  const edited = await open(MARKDOWN.replace("Wait 250", "Wait 260"), { revision: 2 });
  await finished(edited.id);
  assert.deepEqual(fake.asked.slice(asked).flatMap(({ blocks }) => blocks), ["Wait 260 ms before the next attempt."]);
});

test("a long document asks only for what is on and near the screen, and follows it", async () => {
  await start();
  const source = Array.from({ length: 40 }, (_, n) => `Paragraph number ${String(n)} of this text is long enough to stand alone.`).join("\n\n");
  const { id } = await open(source, { mode: "lazy" });
  const reader = new Reader(id);
  const settled = () => [...reader.states.values()].filter(({ status }) => status === "verified").map(({ index }) => index).sort((a, b) => a - b);
  await until("the first screen", () => settled().length === 3);
  await pause(100);
  assert.deepEqual(settled(), [0, 1, 2]);
  assert.equal(reader.complete, false);
  assert.equal((await ask("PUT", `/v1/translations/${id}/focus`, { reader: "r", seq: 2, visible: [30], nearby: [] })).code, 204);
  assert.equal((await ask("PUT", `/v1/translations/${id}/focus`, { reader: "r", seq: 2, visible: [20], nearby: [] })).code, 204);
  await until("the next screen", () => settled().includes(30));
  await pause(100);
  assert.deepEqual(settled(), [0, 1, 2, 30], "an older focus changes nothing");
});

test("drafts of hidden blocks stay here, and pieces go together", async () => {
  fake.pace = 5;
  await start();
  const source = Array.from({ length: 12 }, (_, n) => `Block ${String(n)} ` + "has quite a few more words to say ".repeat(6)).join("\n\n");
  const { id } = await open(source, { focus: { reader: "r", seq: 1, visible: [0], nearby: [] } });
  const reader = await finished(id);
  const drafts = reader.events.filter(({ name }) => name === "delta");
  assert(drafts.length > 2 && drafts.every(({ data }) => data["index"] === 0), String(drafts.length));
  assert(drafts.length < 42, "fewer events than pieces");
  const plain = [...reader.states.values()].reduce((sum, { translation = "" }) => sum + translation.length, 0);
  // One event for each piece would take eighteen times the text.
  assert(reader.bytes < plain * 3, `${String(reader.bytes)} for ${String(plain)}`);
});

test("a line that takes nothing holds back steps, not a backlog", async () => {
  fake.pace = 0;
  settings = { ...settings, concurrency: 4 };
  await start();
  const source = Array.from({ length: 500 }, (_, n) => `Paragraph ${String(n)} ` + "with a number of words in it ".repeat(30)).join("\n\n");
  const { id, units } = await open(source, { focus: { reader: "r", seq: 1, visible: [...Array(500).keys()], nearby: [] } });
  const free = Promise.withResolvers<void>();
  const reader = new Reader(id, A, free.promise);
  for (let before = -1; before !== fake.asked.length; await pause(700)) before = fake.asked.length;
  free.resolve();
  await until("a complete document", () => reader.complete);
  assert.equal([...reader.states.values()].filter(({ status }) => status === "verified").length, units.length);
  assert(reader.bytes < source.length * 2, String(reader.bytes / source.length));
});

test("leaving withdraws the work, and what was paid for is kept", async () => {
  fake.pace = 4;
  await start();
  const source = Array.from({ length: 60 }, (_, n) => `Paragraph ${String(n)} ` + "with a number of words in it ".repeat(14)).join("\n\n");
  const { id } = await open(source);
  const reader = new Reader(id);
  await until("a first request", () => fake.asked.length > 0);
  assert.equal((await ask("DELETE", `/v1/translations/${id}?reader=r`)).code, 204);
  await until("the end of the stream", () => reader.ended);
  await pause(1500);
  const asked = fake.asked.length;
  assert(asked <= 2, String(asked));
  assert.equal(new Set(fake.asked.flatMap(({ blocks }) => blocks)).size < 60, true);
  await pause(300);
  assert.equal(fake.asked.length, asked);
  const again = await open(source);
  assert(again.states.some(({ status }) => status === "verified"));
});

test("a lost line may come back, and one that stays away ends the document", async () => {
  await start();
  const { id } = await open();
  const first = await finished(id);
  first.leave();
  await pause(50);
  const second = await finished(id);
  assert.equal(second.states.size, first.states.size);
  second.leave();
  await pause(TIMES.leave + 150);
  const gone = new Reader(id);
  await until("an answer", () => gone.ended);
  assert.equal(gone.code, 404);
});

test("persons and readers are apart", async () => {
  await start();
  const { id } = await open();
  const other = new Reader(id, B);
  await until("an answer", () => other.ended);
  assert.equal(other.code, 404);
  assert.equal((await ask("PUT", `/v1/translations/${id}/focus`, { reader: "r", seq: 9, visible: [], nearby: [] }, B)).code, 404);
  assert.equal((await ask("PUT", `/v1/translations/${id}/focus`, { reader: "x", seq: 9, visible: [], nearby: [] })).code, 404);
  await finished(id);
  const asked = fake.asked.length;
  await finished((await open(MARKDOWN, {}, B)).id, B);
  assert(fake.asked.length > asked, "nobody gets what was translated for another person");
});

test("an erased library leaves no text in the files, and others stay", async () => {
  await start();
  const secret = "The unusual word zymurgy names one deleted document.";
  const first = new Reader((await open(secret)).id);
  await until("a complete document", () => first.complete);
  await finished((await open("Another document with its own words.", { library: OTHER })).id);
  const held = async (word: string) => (await Promise.all(["db", "db-wal"].map((name) => readFile(join(dir, name)).catch(() => Buffer.alloc(0)))))
    .some((bytes) => bytes.includes(word));
  assert.equal(await held("zymurgy"), true);
  assert.equal((await ask("DELETE", `/v1/documents?library=${LIBRARY}`, undefined, B)).code, 204);
  assert.equal(await held("zymurgy"), true, "another person erases nothing of this one");
  assert.equal((await ask("DELETE", `/v1/documents?library=${LIBRARY}`)).code, 204);
  await until("the end of the open document", () => first.ended);
  assert.equal(await held("zymurgy"), false);
  assert.equal(await held("its own words"), true);
  assert.equal((await ask("DELETE", `/v1/documents?library=${LIBRARY}`)).code, 204, "again at any time");
  assert.equal((await ask("DELETE", "/v1/documents?library=x")).code, 400);
  assert.equal((await stat(join(dir, "db"))).mode & 0o077, 0);
});

test("the budget stops requests before they start, and says so", async () => {
  settings = { ...settings, limits: { dailyUsd: 0.000001, monthlyUsd: 1 } };
  await start();
  const reader = new Reader((await open()).id);
  await until("a pause", () => reader.degraded === "budget");
  assert.equal(fake.asked.length, 0);
  const usage = JSON.parse((await ask("GET", "/v1/usage")).text) as Record<string, unknown>;
  assert.deepEqual(usage, { destination: new URL(fake.url).host, model_name: "stand-in", stopped: "budget",
    day_micros: 0, day_limit_micros: 1, month_micros: 0, month_limit_micros: 1_000_000 });
  await until("a line in the journal", () => lines.includes("translation pauses: budget"));
});

const spent = async () => (JSON.parse((await ask("GET", "/v1/usage")).text) as { day_micros: number }).day_micros;

test("a lost store gives no budget back", async () => {
  await start();
  await finished((await open()).id);
  const before = await spent();
  assert(before > 0);
  await stop();
  for (const end of ["", "-wal", "-shm"]) await rm(settings.database + end, { force: true });
  settings = { ...settings, limits: { dailyUsd: before / 1e6, monthlyUsd: 3 } };
  const asked = fake.asked.length;
  await start();
  assert.equal(await spent(), before);
  const reader = new Reader((await open()).id);
  await until("a pause", () => reader.degraded === "budget");
  assert.equal(fake.asked.length, asked);
});

test("without the record of spending nothing is asked, and erasing goes on", async () => {
  for (const damage of [() => rm(settings.spending), () => writeFile(settings.spending, "this is no database, and long enough")]) {
    await damage();
    await start();
    const reader = new Reader((await open()).id);
    await until("a pause", () => reader.degraded === "authentication");
    assert.equal((await ask("DELETE", `/v1/documents?library=${LIBRARY}`)).code, 204);
    assert.equal(fake.asked.length, 0);
    assert(lines.some((line) => line.includes("the record of spending")));
    await stop();
  }
});

test("many versions make room, and nothing is lost, asked twice or left behind", async () => {
  const version = (n: number) => `${MARKDOWN}\n\nVersion ${String(n)} ends here.`;
  await start(undefined, KEY, weight(version(0)) * 4);
  const open0 = new Reader((await open(version(0), { path: "kept" })).id);
  await until("a complete document", () => open0.complete);
  for (let n = 1; n < 12; n++) {
    const { id } = await open(version(n), { revision: n });
    await finished(id);
    await ask("DELETE", `/v1/translations/${id}?reader=r`);
  }
  await until("the end of a document that was open all the time", () => open0.ended);
  const blocks = fake.asked.flatMap(({ blocks: some }) => some);
  assert.equal(new Set(blocks).size, blocks.length, "nothing is paid twice");
  const again = await finished((await open(version(0), { path: "kept" })).id);
  assert([...again.states.values()].every(({ status }) => status === "verified"));
  assert.equal(fake.asked.flatMap(({ blocks: some }) => some).length, blocks.length);
});

test("what fits later gets 429, and what never fits 413", async () => {
  const version = (n: number) => `${MARKDOWN}\n\nVersion ${String(n)} ends here.`;
  const one = weight(version(0));
  await start(undefined, KEY, one * 4);
  const read = await finished((await open(version(0), { path: "read" })).id);
  for (const n of [1, 2]) await ask("DELETE", `/v1/translations/${(await open(version(n))).id}?reader=r`);
  const large = version(0) + "|".repeat(Math.floor(one * 0.9 / 513));
  assert.equal((await ask("POST", "/v1/translations", sent(large))).code, 429);
  assert.equal((await ask("POST", "/v1/translations", sent(version(0).repeat(3)))).code, 413);
  assert.equal(read.ended, false, "who reads is not disturbed");
});

test("a new start waits for the answer under way, and an erase for both", async () => {
  fake.pace = 20;
  const text = "An unusual zymurgy block that is on its way. ".repeat(3);
  const other = "Other words. ".repeat(10);
  await start(undefined, KEY, weight(text) * 2);
  const filler = await open("Left already.", { path: "filler" });
  await finished(filler.id);
  await ask("DELETE", `/v1/translations/${filler.id}?reader=r`);
  const { id } = await open(text, { path: "one" });
  await until("a request", () => fake.asked.length === 2);
  await ask("DELETE", `/v1/translations/${id}?reader=r`);
  const next = open(other, { library: OTHER });
  await pause(50);
  const erased = ask("DELETE", `/v1/documents?library=${LIBRARY}`);
  await next;
  assert.equal((await erased).code, 204);
  const held = (await Promise.all(["db", "db-wal"].map((name) => readFile(join(dir, name)).catch(() => Buffer.alloc(0))))).some((bytes) => bytes.includes("zymurgy"));
  assert.equal(held, false);
});

test("while nobody reads, room is made early", async () => {
  const sdk = new Sdk(settings, KEY, undefined, (line) => lines.push(line), TIMES, weight(MARKDOWN) * 2);
  const first = await sdk.current();
  const asked = decodeReaderDocument(sent(MARKDOWN, { frontmatter: true }));
  assert(!(asked instanceof Refusal));
  await sdk.open(A, asked);
  sdk.tidy();
  assert.equal(await sdk.current(), first, "not while it is open");
  sdk.documents.forget(A, LIBRARY);
  await pause(300);
  sdk.tidy();
  assert.notEqual(await sdk.current(), first);
  await sdk.close();
});

test("a refused key pauses, asks no more by itself, and goes on when a person retries", async () => {
  fake.refuse = 401;
  await start();
  const { id } = await open();
  const reader = new Reader(id);
  await until("a pause", () => reader.degraded === "authentication");
  const asked = fake.asked.length;
  await pause(TIMES.look * 3);
  assert.equal(fake.asked.length, asked);
  fake.refuse = undefined;
  assert.equal((await ask("POST", `/v1/translations/${id}/retranslate`, { units: [1] })).code, 204);
  await until("a complete document", () => reader.complete && reader.degraded === null);
  assert([...reader.states.values()].every(({ status }) => status === "verified"));
});

test("a person can have one block again", async () => {
  await start();
  const { id } = await open();
  const reader = await finished(id);
  const asked = fake.asked.length;
  fake.edit = (source) => `${source} 新`;
  assert.equal((await ask("POST", `/v1/translations/${id}/retranslate`, { units: [1, 999] })).code, 204);
  await until("the new text", () => reader.states.get(1)?.translation?.endsWith("新") === true);
  assert.equal(fake.asked.length, asked + 1);
  assert.equal(fake.asked.at(-1)?.blocks.length, 1);
});

test("without a key nothing is asked, and what was deleted is still erased", async () => {
  await start(undefined, "");
  await stop();
  const made = companion(settings, undefined, undefined, (line) => lines.push(line), TIMES);
  running = made;
  await rm(socket, { force: true });
  await new Promise<void>((ready) => made.server.listen({ path: socket }, ready));
  const reader = new Reader((await open()).id);
  await until("a pause", () => reader.degraded === "authentication");
  assert.equal((await ask("DELETE", `/v1/documents?library=${LIBRARY}`)).code, 204);
  assert.equal(fake.asked.length, 0);
});

test("text goes only where the person agreed", async () => {
  await start();
  const { code } = await ask("POST", "/v1/translations", sent(MARKDOWN), A, { "x-destination": "elsewhere.test" });
  assert.equal(code, 403);
  assert.equal(fake.asked.length, 0);
});

test("a first block between dashes is text when the reader says so", async () => {
  await start();
  const source = "---\n\nFirst part of it.\n\n---\n\nSecond part.";
  const ranges = async (frontmatter: boolean) => (await open(source, { frontmatter, path: String(frontmatter) })).units.map(({ from, to }) => source.slice(from, to));
  assert.deepEqual(await ranges(false), ["First part of it.", "Second part."]);
  assert.deepEqual(await ranges(true), ["Second part."]);
});

test("the wiki reaches the provider, and a broken one is named at the start", async () => {
  const wiki = await readFile(new URL("../wiki.md", import.meta.url), "utf8");
  await start(wiki);
  await finished((await open()).id);
  assert(fake.asked[0]?.instructions.includes("worktree"));
  await stop();
  assert.throws(() => companion(settings, KEY, "# nothing", () => undefined, TIMES));
});

test("settings are read strictly, and no message quotes them", async () => {
  const file = join(dir, "settings.json");
  const good = { ...settings, provider: "https://api.openai.com/v1" };
  const write = (value: object) => writeFile(file, JSON.stringify(value));
  await write(good);
  assert.equal(readSettings(file).provider, good.provider);
  for (const wrong of [{ provider: "http://api.openai.com/v1" }, { provider: "https://u:secret@x.test" }, { limits: { dailyUsd: 0, monthlyUsd: 1 } },
    { price: { input: 1 } }, { more: 1 }, { database: "db" }, { spending: undefined }, { concurrency: 99 }]) {
    await write({ ...good, ...wrong });
    assert.throws(() => readSettings(file), (error: Error) => !error.message.includes("secret"));
  }
  const key = join(dir, "key");
  assert("why" in readKey(key));
  await writeFile(key, `${KEY}\n`, { mode: 0o600 });
  assert.deepEqual(readKey(key), { key: KEY });
  await chmod(key, 0o644);
  assert("why" in readKey(key));
  await chmod(key, 0o600);
  await writeFile(key, "missing");
  assert("why" in readKey(key));
});

test("no line of the journal holds text, a name or the key", async () => {
  fake.refuse = 500;
  await start();
  const reader = new Reader((await open()).id);
  await until("a pause", () => reader.degraded === "unavailable");
  await until("a line", () => lines.length > 0);
  assert(!/Retry|worker|sk-|aaaa|1111/.test(lines.join("\n")), lines.join("\n"));
});

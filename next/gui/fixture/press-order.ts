import { requestBody, fieldAt, textBody, objectValue, objects, required, readCommand } from "./inspect.ts";
import { isTruthy } from "../truth.ts";
// Random presses of one person on two devices and two tabs against the real
// service. Requests reach it one after the other, so the fixture knows the
// true order and says what each text must do. What a tab knew comes from the
// rows it was handed to show and the buttons pressed there, never from an
// answer that was read and then dropped.
//
// | Pressed, then                        | The text at the service             |
// | ------------------------------------ | ----------------------------------- |
// | Send & pause, still paused           | waits                               |
// | Send & pause, resumed since          | refused, stays with the person      |
// | Send, nothing since                  | runs, or waits its turn             |
// | Send, a Pause since that stands      | waits                               |
// | Send, a Stop since that stands       | waits, the queue shows Resume       |
// | Send, a Stop since, resumed since    | runs, or waits its turn             |
// | a Stop the author knew, then Send    | goes on, unless others wait: refused|
// | a Stop unseen by the author, Send    | waits, as if the Stop came later    |
// A refused text stays with the person. A cut, a lost answer, a busy refusal,
// a reload, a second tab and a second device change none of these. Known is a
// Stop this tab has read, or pressed in this browser after one it has read.
import assert from "node:assert/strict";
import { Delivery, ledger } from "../dispatch.ts";
import { Matrix } from "../line.ts";
import { type Press, Presses } from "../pressed.ts";
import { Service, type Call } from "../service.ts";
import { Memory, locks } from "./journal.ts";

const session = "n-a";
const BUSY = "not accepted: session busy, retry with the same operation ID";
// The actor works on an earlier input. Nothing was decided about this one.
const PENDING = "not accepted: previous input still pending, command not sent";
const seeds = (process.argv[3] ?? "1-8").split("-").map(Number);
let seed = 0;
const rnd = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
const chance = (p: number) => rnd() < p;

const raw: Call = async (path, init) => {
  const headers = new Headers(init.headers);
  headers.set("host", "service.invalid");
  headers.set("origin", "https://service.invalid");
  headers.set("cookie", "__Host-session=synthetic");
  return fetch("http://" + process.argv[2] + path, { ...init, headers });
};
type Reply = { tag: string; rule?: string; items?: { prompt: string; state: { tag: string } }[];
  queue?: { prompts: string[] }; summary?: { paused?: boolean }; next?: object };
function replyBody(data:unknown):Reply {
  const row=objectValue(data), rule=row["rule"],items=row["items"],queue=row["queue"],summary=row["summary"],next=row["next"];
  const prompts=queue==null?undefined:fieldAt(queue,"prompts");
  if(prompts!=null&&!Array.isArray(prompts))throw Error("Invalid queue");
  return {
    tag:textBody(row["tag"]),
    ...(rule===undefined?{}:{rule:textBody(rule)}),
    ...(items===undefined?{}:{items:objects(items).map(item=>({prompt:textBody(item["prompt"]), state:{tag:textBody(fieldAt(item,"state","tag"))}}))}),
    ...(prompts==null?{}:{queue:{prompts:prompts.map(textBody)}}),
    ...(summary===undefined?{}:{summary:{paused:fieldAt(summary,"paused")===true}}),
    ...(next==null?{}:{next:objectValue(next)}),
  };
}
const ask = async (body: object) => {
  const reply = await raw("/v1/commands", { method: "POST",
    headers: { "content-type": "application/json", "matrix-reads": "paused,pause_mark" }, body: JSON.stringify(body) });
  return { reply, body: replyBody(await reply.clone().json()) };
};
const mark = ledger((await ask({ tag: "history", session })).reply);
assert((mark != null && mark !== ""));

// What is true at the service.
/** A Stop alone keeps a decision of its own, which no unpause answers. */
let asked = false;
let paused = false, stopped = false, running: string | undefined = "first";
let queue: string[] = [];
let stops: string[] = [];
const taken = new Set<string>(["first"]), closed = new Set<string>();
const seen: Record<string, number> = {};
const log: string[] = [];
interface Truth { held: boolean; knows: ReadonlySet<string>; before: readonly string[]; ended?: string }
const texts = new Map<string, Truth>();
const settled = new Set<string>();
/** The Stops behind each mark of the service. */
const behind = new Map<string, readonly string[]>();

async function real() {
  let { body } = await ask({ tag: "history", session });
  const items = [...body.items ?? []];
  while (body.next != null) {
    body = (await ask({ tag: "history", session, after: body.next })).body;
    items.push(...body.items ?? []);
  }
  return {
    running: items.find(it => it.state.tag === "running")?.prompt,
    queue: body.queue?.prompts ?? [],
    paused: body.summary?.paused === true,
  };
}
async function same() {
  let now;
  for (let i = 0; i < 500; i++) {
    now = await real();
    if (now.running === running && now.paused === paused && JSON.stringify(now.queue) === JSON.stringify(queue)) return;
    await Bun.sleep(10);
  }
  assert.deepEqual(now, { running, queue, paused });
}
const next = () => {
  if (running === undefined && !paused && !stopped) running = queue.shift();
};
const release = (all: boolean) => {
  paused = false;
  if (all || !asked) stopped = asked = false;
};
/** The table above. */
function text(op: string): "taken" | "refused" {
  const it = texts.get(op);
  assert(it != null);
  const count = (what: string) => { it.ended = what; seen[what] = (seen[what] ?? 0) + 1; };
  assert(it.before.every(hold => settled.has(hold)), "a text overtook an earlier Pause or Stop of its own device");
  if (it.held && !paused) { count("held, resumed"); return "refused"; }
  // Back over the Stops of the own hand to the last one of another.
  const other = stops.findLast(stop => it.knows.has(stop) || !it.before.includes(stop));
  if (stopped && other !== undefined && !it.knows.has(other)) {
    count("later Stop");
    paused = true;
    asked = false;
    queue.push(op);
    return "taken";
  }
  if (paused) { count(it.held ? "held" : "paused"); asked = false; queue.push(op); return "taken"; }
  if (stopped && (queue.length > 0 || running !== undefined)) { count("choose"); return "refused"; }
  const known = stopped;
  stopped = asked = false;
  queue.push(op);
  next();
  count(known ? "after a known Stop" : running === op ? "runs" : "its turn");
  return "taken";
}

let turn: Promise<unknown> = Promise.resolve();
/** The adapter takes a thrown error for a lost answer, so the first is kept. */
let wrong: unknown;
const alone = <T>(run: () => Promise<T>): Promise<T> => {
  const kept = async () => {
    if (isTruthy(wrong)) throw Error("stopped");
    try { return await run(); } catch (error) {
      if (error instanceof assert.AssertionError) wrong ??= error;
      throw error;
    }
  };
  const mine = turn.then(kept, kept);
  turn = mine.catch(() => undefined);
  return mine;
};

class Browser {
  journal = new Memory();
  lock = locks();
  local = new Map<string, string>();
  holds: string[] = [];
  /** The page's own outbox: a text, its number and its press in one row. */
  outbox = new Map<string, { text: string; press: Press }>();
  online = true;
  readonly tabs: Tab[] = [];
}
const store = (map: Map<string, string>) => ({
  getItem: (key: string) => map.get(key) ?? null,
  setItem: (key: string, value: string) => void map.set(key, value),
  removeItem: (key: string) => void map.delete(key),
});

class Tab {
  readonly kept = new Map<string, string>();
  knows = new Set<string>();
  reads = 0;
  life = 0;
  line!: Matrix;
  service!: Service;
  presses!: Presses;
  seenMark: string | undefined;
  broken = false;
  readonly name: string;
  readonly browser: Browser;
  constructor(name: string, browser: Browser) {
    this.name = name;
    this.browser = browser;
    browser.tabs.push(this);
  }
  wire(life: number): Call {
    return async (path, init) => {
      const query=path==="/v1/commands"?requestBody(init.body):undefined;
      if (query?.tag === "history") this.reads++;
      try {
        await Bun.sleep(rnd() * 2);
        if (!this.browser.online || life !== this.life) throw Error("offline");
        if (query?.tag === "info" && this.broken) return new Response(null, { status: 404 });
        if (query == null || query.tag === "info" || query.tag === "list" || query.tag === "lookup") return await raw(path, init);
        if (query.tag === "history") {
          return await alone(async () => {
            const reply = await raw(path, init);
            const hold=fieldAt(await reply.clone().json(),"pause_mark");
            if ((typeof hold === "string" && hold !== "")) behind.set(hold, [...stops]);
            return reply;
          });
        }
        return await alone(async () => {
          const q:{tag:string;operation:string;paused?:boolean;prompt?:string}=readCommand(init.body);
          const what = `${this.name} ${q.tag}${q.paused ?? ""} ${q.operation}`;
          if (chance(0.2)) { log.push(what + " cut"); throw Error("cut"); }
          if (q.tag === "prompt" && !taken.has(q.operation) && !closed.has(q.operation) && chance(0.25)) {
            log.push(what + " busy");
            return Response.json({ tag: "error", field: "operation", value: "", rule: BUSY },
              { status: 409, headers: { "matrix-ledger": required(mark) } });
          }
          const fresh = !taken.has(q.operation) && !closed.has(q.operation);
          const reply = await raw(path, init);
          const answer = replyBody(await reply.clone().json());
          const expected = q.tag === "prompt" && fresh && answer.rule !== BUSY && answer.rule !== PENDING ? text(q.operation) : undefined;
          log.push(`${what} ${answer.tag} ${answer.rule ?? ""} ${texts.get(q.operation)?.ended ?? ""}`);
          if (expected !== undefined) assert.equal(reply.ok, expected === "taken", JSON.stringify(answer));
          if (q.tag === "close" && answer.tag === "closed") closed.add(q.operation);
          if (reply.ok && fresh && q.tag !== "close") {
            taken.add(q.operation);
            if (q.tag === "pause") paused = q.paused === true;
            if (q.tag === "stop") {
              stopped = asked = true;
              stops.push(q.operation);
              if (running === q.prompt) running = undefined;
            }
            if (q.tag === "resume" || (q.tag === "pause" && q.paused !== true)) release(q.tag === "resume");
            next();
          }
          if ((q.tag === "pause" || q.tag === "stop") && (reply.ok || reply.status === 409)) settled.add(q.operation);
          await same();
          if (chance(0.2)) { log.push(what + " answer lost"); throw Error("lost"); }
          return reply;
        });
      } finally {
        if (query?.tag === "history") this.reads--;
      }
    };
  }
  async open() {
    const life = ++this.life, { browser } = this;
    this.presses = new Presses(() => store(this.kept), () => store(browser.local));
    const wire = this.wire(life);
    const delivery = new Delivery("person", required(mark), browser.journal, wire, () => life === this.life, () => undefined,
      browser.lock, async () => Bun.sleep(3 + rnd() * 8));
    delivery.resends.session = () => "codex";
    this.service = new Service((path, init) => delivery.call(path, init));
    this.line = new Matrix(this.service, store(browser.local), 10_000, 5, undefined, 10_000, this.presses);
    const own = this.service.onHold;
    this.service.onHold = (id, operation) => {
      own?.(id, operation);
      browser.holds.push(operation);
    };
    this.line.ledger = () => required(mark);
    await delivery.resume();
    await this.line.connect(message => {
      this.show(message);
      const cmid = message["cmid"];
      if (message["type"] === "command_result" && typeof cmid === "string") browser.outbox.delete(cmid);
    }, { queue_control: true }).catch(() => undefined);
    await this.line.changed(session).catch(() => undefined);
    this.resend();
  }
  /** The page puts a row into its state. */
  show(message: Record<string, unknown>) {
    const hold = message["type"] === "session_updated" &&
      fieldAt(message,"session","matrix_hold");
    if (typeof hold!=="string"||hold==="") return;
    this.presses.see(session, hold);
    this.seenMark = hold;
    for (const stop of behind.get(hold) ?? []) this.knows.add(stop);
  }
  /** Opens the details. Most of them fail beside a history that was read. */
  async info() {
    this.broken = chance(0.7);
    await this.line.info(session).catch(() => undefined);
    this.broken = false;
  }
  /** Reads the conversation. The page can leave before it takes the answer. */
  async read() {
    const taken = chance(0.4), life = this.life;
    const answer = await this.line.bootstrap(session).catch(() => undefined);
    if (taken && life === this.life && answer != null) for (const message of objects(answer["messages"])) this.show(message);
  }
  /** The page sends its whole outbox again whenever a line opens. */
  resend() {
    for (const [cmid, { text, press }] of this.browser.outbox)
      void this.line.receive({ type: "submit", session_id: session, cmid, text, press }).catch(() => undefined);
  }
  async quiet() {
    for (let still = 0; still < 3; still = (this.reads !== 0 && !Number.isNaN(this.reads)) ? 0 : still + 1) await Bun.sleep(1);
  }
  async send(cmid: string, pause: boolean) {
    await this.quiet();
    const truth: Truth = { held: pause, knows: new Set(this.knows), before: [...this.browser.holds] };
    const press = { ...this.presses.press(session), ledger: required(mark) };
    if (pause) {
      const told = Promise.withResolvers<boolean>();
      const { line } = this;
      const done = line.receive({ type: "set_paused", session_id: session, paused: true });
      // The page only goes on when it hears of the pause.
      void done.then(() => told.resolve(taken.has(this.browser.holds.at(-1) ?? "")), () => told.resolve(false));
      if (!await Promise.race([told.promise, Bun.sleep(1500).then(() => false)])) return;
    }
    texts.set(cmid, truth);
    this.browser.outbox.set(cmid, { text: cmid, press: pause ? { ...press, held: true } : press });
    void this.line.receive({ type: "submit", session_id: session, cmid, text: cmid,
      press: required(this.browser.outbox.get(cmid)).press }).catch(() => undefined);
  }
  async stop() {
    const prompt = running;
    if (prompt === undefined) return;
    void this.service.command({ tag: "stop", session, operation: "s-" + crypto.randomUUID(), prompt }, this.seenMark).catch(error => globalThis.reportError(error));
  }
  resume() {
    void this.line.receive({ type: "set_paused", session_id: session, paused: false }).catch(() => undefined);
  }
}

let number = 0;
const end = () => alone(async () => {
  if (running === undefined) return;
  // The host fixture ends the turn of the fake worker.
  console.log("end");
  running = undefined;
  next();
  await same();
});

async function run() {
  log.length = 0;
  const home = new Browser(), other = new Browser();
  const tabs: [Tab,Tab,Tab] = [new Tab("a", home), new Tab("b", home), new Tab("c", other)];
  await Promise.all(tabs.map(tab => tab.open()));
  // The queue is still free: a Stop that a failed read found, and a text.
  if (chance(0.4)) {
    const [first, , last] = tabs;
    log.push("a STOP, c READ");
    await first.stop();
    await Bun.sleep(rnd() * 40);
    await (chance(0.6) ? last.info() : last.read());
    await last.send("p-" + ++number, false);
  }
  let stopper: Tab | undefined;
  for (let i = 0; i < 14; i++) {
    // Often the text comes from the hand that just stopped the turn.
    const after = stopper != null && chance(0.6) ? stopper : undefined;
    stopper = undefined;
    const tab = after ?? required(tabs[Math.floor(rnd() * 3)]);
    const what = after != null ? rnd() * 0.5 : rnd();
    const name = "p-" + ++number;
    if (what < 0.36) { log.push(`${tab.name} SEND ${name}`); await tab.send(name, false); }
    else if (what < 0.5) { log.push(`${tab.name} SEND & PAUSE ${name}`); await tab.send(name, true); }
    else if (what < 0.65) { log.push(`${tab.name} STOP`); await tab.stop(); stopper = tab; }
    else if (what < 0.75) { log.push(`${tab.name} RESUME`); tab.resume(); }
    else if (what < 0.83) {
      tab.browser.online = !tab.browser.online;
      log.push(`${tab.name} online ${tab.browser.online}`);
      if (tab.browser.online) for (const it of tab.browser.tabs) it.resend();
    } else if (what < 0.9) {
      log.push(`${tab.name} RELOAD`);
      tab.line.close();
      if (chance(0.3)) { tab.kept.clear(); tab.knows = new Set(); }
      void tab.open().catch(error => globalThis.reportError(error));
    } else if (what < 0.95) {
      log.push(`${tab.name} READ`);
      await (chance(0.6) ? tab.info() : tab.read());
      stopper = tab;
    } else { log.push("END"); await end(); }
    if (chance(0.5)) await Bun.sleep(rnd() * 25);
  }
  home.online = other.online = true;
  for (const tab of tabs) tab.resend();
  for (let i = 0, still = 0; i < 1000 && still < 40; i++) {
    await Bun.sleep(10);
    still = home.journal.rows.length > 0 || other.journal.rows.length > 0 ? 0 : still + 1;
  }
  await alone(same);
  assert.deepEqual([home.journal.rows, other.journal.rows], [[], []]);
  for (const tab of tabs) { tab.life++; tab.line.close(); }
  await Bun.sleep(30);
  // The next round begins with a free queue and one running turn.
  await alone(async () => {
    if (paused || stopped) {
      const release = { ...(stopped ? { tag: "resume" } : { tag: "pause", paused: false }), session, operation: "r-" + ++number };
      let free = await ask(release);
      while (free.body.rule === BUSY || free.body.rule === PENDING) free = await ask(release);
      assert(free.reply.ok, JSON.stringify(free.body));
      paused = stopped = asked = false;
      next();
      await same();
    }
  });
  while (queue.length > 0) await end();
  if (running === undefined) await alone(async () => {
    const op = "p-" + ++number;
    const reply = await ask({ tag: "prompt", session, operation: op, text: op });
    assert(reply.reply.ok, JSON.stringify(reply.body));
    taken.add(op);
    running = op;
    await same();
  });
}

process.on("unhandledRejection", () => undefined);
for (let one = required(seeds[0]); one <= required(seeds[1]); one++) {
  seed = one * 7919;
  await run().catch((error: unknown) => { wrong ??= error; });
  if (isTruthy(wrong)) {
    console.error(`seed ${one}\n${log.join("\n")}`);
    console.error(wrong);
    process.exit(1);
  }
}
console.error(JSON.stringify(seen));
process.exit(0);

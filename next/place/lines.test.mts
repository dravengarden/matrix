// The four lines as they are installed: the options of the unit, the rules of
// `sshd.conf`, a real sshd, ssh and nc, and two stand-ins for the proxy exits.
// Only names, ports and keys are made up.
import assert from "node:assert/strict";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import * as net from "node:net";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { after, afterEach, before, test } from "node:test";
import { answer, free, lineArgs, need, type Phone, sleep, socksDoor, sshdRules, Stand, until, Wire } from "./stand.mts";

const dir = mkdtempSync(join(tmpdir(), "lines-"));
const name = userInfo().username;
const stand = new Stand();
type Line = "a-calls" | "a-long" | "b-calls" | "b-long";
const LINES: readonly Line[] = ["a-calls", "a-long", "b-calls", "b-long"];
const ports = new Map<Line, number>();
let door = 0, sshd: ChildProcess | undefined, over = false;
const running = new Map<Line, ChildProcess>();
const write = (operation: string): string => JSON.stringify({ tag: "prompt", operation });
const count = (operation: string): number => stand.done.filter((one) => one === operation).length;

const socks = socksDoor();
const socksPort = (): number => (socks.address() as net.AddressInfo).port;
const exits = { a: new Wire(socksPort), b: new Wire(socksPort) };

/** As the unit starts it, with our key, our ports and our sshd. */
function open(line: Line, more: string[] = [], listen = `127.0.0.1:${ports.get(line)}`, edge = `127.0.0.1:${stand.edgePort}`): ChildProcess {
  const args = lineArgs({ known: join(dir, "known_hosts"), key: join(dir, "user"), proxy: `127.0.0.1:${exits[line[0] as "a" | "b"].port}`, listen, edge, user: `${name}@127.0.0.1` });
  return spawn(need("SSH"), ["-p", String(door), ...more, ...args], { stdio: ["ignore", "ignore", "pipe"] });
}
/** systemd starts it again two seconds after its end. */
function keep(line: Line): void {
  const child = open(line);
  running.set(line, child);
  child.stderr?.on("data", (data: Buffer) => { if (process.env["SHOW"] !== undefined) process.stderr.write(`${line}: ${data.toString()}`); });
  child.once("exit", () => { if (!over) setTimeout(() => { if (!over) keep(line); }, 2000); });
}
/** Each line on its own carries an answer of the edge. */
const carries = (line: Line): Promise<boolean> => new Promise((done) => {
  const probe = net.connect(ports.get(line) ?? 0, "127.0.0.1", () => { probe.write("GET / HTTP/1.0\r\n\r\n"); });
  const end = (good: boolean): void => { probe.destroy(); done(good); };
  probe.on("data", () => end(true)).on("error", () => end(false)).on("close", () => done(false));
  setTimeout(() => end(false), 1500);
});
const whole = async (): Promise<void> => {
  await until("all four lines carry", async () => (await Promise.all(LINES.map(carries))).every(Boolean), 60_000);
  await until("the gateway answers", async () => await ask("/v1/me") === 200 && await ask("/v1/watch") === 200, 30_000);
};
const ask = async (path: string, body?: string): Promise<number> => {
  const one = stand.phone();
  try { return (await Promise.race([one.ask(path, {}, body), sleep(2000).then(() => undefined)]))?.status ?? 0; } finally { one.end(); }
};

before(async () => {
  for (const key of ["host", "user"]) execFileSync(need("SSH_KEYGEN"), ["-q", "-t", "ed25519", "-N", "", "-f", join(dir, key)]);
  door = await free();
  for (const line of LINES) ports.set(line, await free());
  writeFileSync(join(dir, "known_hosts"), `matrix-service ${readFileSync(join(dir, "host.pub"), "utf8")}`);
  chmodSync(join(dir, "user"), 0o600);
  await new Promise<void>((done) => socks.listen(0, "127.0.0.1", done));
  await exits.a.listen(); await exits.b.listen();
  const at = (line: Line): string => `127.0.0.1:${ports.get(line)}`;
  stand.at = { A_CALLS: at("a-calls"), A_LONG: at("a-long"), B_CALLS: at("b-calls"), B_LONG: at("b-long") };
  stand.choose = true;
  await stand.start();
  writeFileSync(join(dir, "sshd"), sshdRules(name, join(dir, "user.pub"), `127.0.0.1:${stand.edgePort}`, `Port ${door}\nListenAddress 127.0.0.1\nHostKey ${dir}/host`));
  sshd = spawn(need("SSHD"), ["-D", "-e", "-f", join(dir, "sshd")], { stdio: "ignore" });
  for (const line of LINES) keep(line);
  await whole();
});
afterEach(() => { for (const exit of Object.values(exits)) { exit.delay = 0; exit.rate = undefined; exit.release(); } });
after(async () => {
  over = true;
  for (const line of running.values()) { line.kill("SIGCONT"); line.kill("SIGKILL"); }
  sshd?.kill("SIGKILL");
  await stand.end();
  for (const exit of Object.values(exits)) exit.end();
  socks.close();
  rmSync(dir, { recursive: true, force: true });
});

test("the key opens the service's edge and nothing else", async () => {
  const other = net.createServer((one) => one.end("reached")).listen(0, "127.0.0.1");
  await new Promise((done) => other.once("listening", done));
  const way = await free(), back = await free();
  const line = open("a-calls", [], `127.0.0.1:${way}`, `127.0.0.1:${(other.address() as net.AddressInfo).port}`);
  const inward = open("a-calls", ["-R", `127.0.0.1:${back}:127.0.0.1:${stand.edgePort}`], `127.0.0.1:${await free()}`);
  const ended = new Promise((done) => inward.once("exit", done));
  try {
    let text = "";
    await until("the connection is refused", () => new Promise((done) => {
      const probe = net.connect(way, "127.0.0.1");
      let open = false;
      probe.on("connect", () => { open = true; }).on("data", (data: Buffer) => { text += data.toString(); }).on("error", () => undefined).on("close", () => done(open));
    }));
    assert.equal(text, "");
    // No door at the host of the service either.
    assert.equal(await ended, 255);
    assert.throws(() => execFileSync(need("SSH"), ["-F", "none", "-p", String(door), "-i", join(dir, "user"), "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", `${name}@127.0.0.1`, "echo in"], { stdio: "pipe", timeout: 10_000 }));
  } finally { line.kill("SIGKILL"); inward.kill("SIGKILL"); other.close(); }
});

/** A phone at work: writes, reads, one upload after the other and live text. */
class Work {
  readonly ids: string[] = [];
  readonly said = new Map<string, number>();
  readonly gaps: number[] = [];
  #last = Date.now();
  #on = true;
  #n = 0;
  streams = 0;
  readonly #phone: Phone = stand.phone();
  readonly #ends: Promise<unknown>[] = [];
  readonly #what: string;
  constructor(what: string) {
    this.#what = what;
    stand.handle = (_request, response, seen) => {
      if (!seen.path.includes("follow")) { response.writeHead(200, { "matrix-ledger": "l" }).end("{}"); return; }
      response.writeHead(200, { "content-type": "application/x-ndjson" });
      const timer = setInterval(() => response.write("{}\n"), 200);
      response.on("close", () => clearInterval(timer));
    };
    this.#ends.push(this.#loop(60, "/v1/commands", 700), this.#loop(700, "/v1/uploads/a", 200_000), this.#follow());
  }
  async #loop(every: number, path: string, size: number): Promise<void> {
    const open = new Set<Promise<void>>();
    while (this.#on) {
      const id = `${this.#what}-${path.slice(4, 6)}-${this.#n++}`;
      this.ids.push(id);
      const one = this.#phone.ask(path, { "idempotency-key": id }, JSON.stringify({ tag: "prompt", operation: id, text: "x".repeat(size) })).then((reply) => {
        this.said.set(id, reply.whole ? reply.status : 0);
        if (reply.status === 200 && path === "/v1/commands") { this.gaps.push(Date.now() - this.#last); this.#last = Date.now(); }
      });
      open.add(one); void one.finally(() => open.delete(one));
      await sleep(every);
    }
    await Promise.race([Promise.all(open), sleep(30_000)]);
  }
  async #follow(): Promise<void> {
    while (this.#on) {
      const stream = this.#phone.open("/v1/transcript/follow", {}, "{}");
      this.streams++;
      const end = answer(stream);
      while (this.#on && !stream.closed) await sleep(100);
      stream.close(8);
      await end;
    }
  }
  /** Each write ran at most once, and one that was called done ran. */
  async end(): Promise<string> {
    this.#on = false;
    await Promise.all(this.#ends);
    await sleep(1500);
    this.#phone.end();
    let good = 0, unclear = 0, ran = 0;
    for (const id of this.ids) {
      const times = count(id);
      assert.ok(times <= 1, `${id} ran ${times} times`);
      if (this.said.get(id) === 200) { assert.equal(times, 1, `${id} was called done and never ran`); good++; } else { unclear++; ran += times; }
    }
    return `${this.ids.length} writes: ${good} done, ${unclear} unclear of which ${ran} ran, none twice; longest pause between two answers ${Math.max(...this.gaps)} ms; ${this.streams} streams`;
  }
}
const settle = async (way: "a" | "b"): Promise<void> => {
  await whole();
  if (stand.prefersB !== (way === "b")) {
    // The same fault on the other exit is how the way changes back.
    exits[way === "b" ? "a" : "b"].close();
    await until(`way ${way}`, () => stand.prefersB === (way === "b"), 20_000);
    exits[way === "b" ? "a" : "b"].restore();
    await whole();
  }
  await sleep(11_000);
};

test("one exit dies: calls go on over the other, no write runs twice, and nothing flaps", async () => {
  await settle("a");
  const work = new Work("dead");
  await sleep(2000);
  exits.a.close();
  const moved = await until("way b", () => stand.prefersB, 10_000);
  await sleep(3000);
  exits.a.restore();
  const told = stand.said;
  await sleep(15_000);
  const all = await work.end();
  assert.equal(stand.said, told, "it stays on the good way");
  assert.ok(Math.max(...work.gaps) < 5000);
  console.log(`  way b after ${moved} ms. ${all}`);
});

test("one exit stands still: new calls leave it within seconds, and no write runs twice", async () => {
  await settle("a");
  const work = new Work("still");
  await sleep(2000);
  exits.a.stick();
  const moved = await until("way b", () => stand.prefersB, 15_000);
  // The lines themselves give up after 15 s without an answer.
  await sleep(25_000);
  const all = await work.end();
  assert.ok(moved < 6000, `${moved} ms`);
  assert.ok(Math.max(...work.gaps) < 7000, `${Math.max(...work.gaps)} ms`);
  console.log(`  way b after ${moved} ms. ${all}`);
  exits.a.restore();
  await whole();
});

test("one exit is slow: new calls change over, and what is under way ends in peace", async () => {
  await settle("a");
  const work = new Work("slow");
  await sleep(2000);
  exits.a.delay = 400;
  const moved = await until("way b", () => stand.prefersB, 40_000);
  await sleep(4000);
  const all = await work.end();
  assert.ok([...work.said.values()].every((status) => status === 200), all);
  assert.equal(work.streams, 1);
  console.log(`  way b after ${moved} ms. ${all}`);
});

test("without the program that chooses, a dead exit is still replaced", async () => {
  await settle("a");
  await stand.stop("choice");
  const work = new Work("alone");
  await sleep(1000);
  exits.a.close();
  await sleep(6000);
  const all = await work.end();
  assert.ok(Math.max(...work.gaps) < 5000, `${Math.max(...work.gaps)} ms`);
  console.log(`  ${all}`);
  exits.a.restore();
  stand.startChoice();
  await whole();
});

test("without both exits a phone is refused, so that it takes the service's own address, and served again when they are back", async () => {
  const work = new Work("none");
  await sleep(1000);
  exits.a.close(); exits.b.close();
  await until("it says so", async () => [502, 503].includes(await ask("/v1/me")));
  const gone = await until("it refuses", () => stand.refuses(), 30_000);
  const all = await work.end();
  // It stays so, and a way that is there for a moment does not count.
  for (let n = 0; n < 10; n++) { assert.ok(await stand.refuses()); await sleep(200); }
  exits.a.restore(); exits.b.restore();
  const back = await until("it serves", async () => await ask("/v1/me") === 200, 60_000);
  assert.ok(!stand.shut);
  console.log(`  refused after ${gone} ms, back after ${back} ms. ${all}`);
});

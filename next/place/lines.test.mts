// The two lines as they are installed: the options of the unit, the rules of
// `sshd.conf`, a real sshd and ssh. Only names, ports and keys are made up.
import assert from "node:assert/strict";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import * as net from "node:net";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { free, here, need, sleep, Stand, until } from "./stand.mts";

const dir = mkdtempSync(join(tmpdir(), "lines-"));
const name = userInfo().username;
const stand = new Stand();
const ports: [number, number] = [0, 0];
let door = 0, sshd: ChildProcess | undefined;
const lines: (ChildProcess | undefined)[] = [];
const write = (operation: string): string => JSON.stringify({ tag: "prompt", operation });
const count = (operation: string): number => stand.done.filter((one) => one === operation).length;

/** As the unit starts it, with our key, our ports and our sshd. */
function open(index: 0 | 1, more: string[] = [], port = ports[index]): ChildProcess {
  const unit = readFileSync(join(here, "matrix-place-link@.service"), "utf8");
  const words = /^ExecStart=\S+ (.*)$/m.exec(unit)?.[1]?.split(" ");
  assert.ok(words);
  const args = words.map((word) => word.replace("/etc/matrix-place/known_hosts", join(dir, "known_hosts")).replace("%d/key", join(dir, "user"))
    .replace("%i", String(port)).replace("${EDGE}", `127.0.0.1:${stand.edgePort}`).replace("matrix-place-link@${PLACE_HOST}", `${name}@127.0.0.1`));
  return spawn(need("SSH"), ["-p", String(door), ...more, ...args], { stdio: ["ignore", "ignore", "pipe"] });
}
/** systemd starts it again two seconds after its end. */
let over = false;
function keep(index: 0 | 1): void {
  const line = lines[index] = open(index);
  line.once("exit", () => { if (!over) setTimeout(() => { if (!over) keep(index); }, 2000); });
}
const ask = async (path: string, body?: string): Promise<number> => {
  const one = stand.phone();
  try { return (await Promise.race([one.ask(path, {}, body), sleep(2000).then(() => undefined)]))?.status ?? 0; } finally { one.end(); }
};
const both = async (): Promise<void> => { await until("both lines carry", async () => await ask("/v1/me") === 200 && await ask("/v1/watch") === 200, 40_000); };

before(async () => {
  for (const key of ["host", "user"]) execFileSync(need("SSH_KEYGEN"), ["-q", "-t", "ed25519", "-N", "", "-f", join(dir, key)]);
  [door, ports[0], ports[1]] = [await free(), await free(), await free()];
  writeFileSync(join(dir, "known_hosts"), `[127.0.0.1]:${door} ${readFileSync(join(dir, "host.pub"), "utf8")}`);
  const rules = readFileSync(join(here, "sshd.conf"), "utf8").replace("matrix-place-link\n", `${name}\n`).replace("/etc/matrix-place/link.pub", join(dir, "user.pub"))
    .replace("7601", String(ports[0])).replace("7602", String(ports[1]));
  writeFileSync(join(dir, "sshd"), `Port ${door}\nListenAddress 127.0.0.1\nHostKey ${dir}/host\nStrictModes no\nPidFile none\nUsePAM no\n${rules}`);
  chmodSync(join(dir, "user"), 0o600);
  stand.at = [`127.0.0.1:${ports[0]}`, `127.0.0.1:${ports[1]}`];
  sshd = spawn(need("SSHD"), ["-D", "-e", "-f", join(dir, "sshd")], { stdio: "ignore" });
  await stand.start();
  keep(0); keep(1);
  await both();
});
after(async () => {
  over = true;
  for (const line of lines) { line?.kill("SIGCONT"); line?.kill("SIGKILL"); }
  sshd?.kill("SIGKILL");
  await stand.end();
  rmSync(dir, { recursive: true, force: true });
});

test("the key opens these two lines and nothing else", async () => {
  const other = await free(), way = await free();
  const line = open(0, [], other);
  assert.equal(await new Promise((done) => line.once("exit", done)), 255);
  // A way into the place: the client listens, and sshd refuses each connection.
  const inward = open(0, ["-o", "ExitOnForwardFailure=no", "-L", `127.0.0.1:${way}:127.0.0.1:${stand.edgePort}`], other);
  try {
    let ended = false;
    await until("the client listens", () => new Promise((done) => {
      const probe = net.connect(way, "127.0.0.1", () => { done(true); });
      probe.on("error", () => done(false)).on("close", () => { ended = true; });
    }));
    await until("the connection is refused", () => ended, 5000);
  } finally { inward.kill("SIGKILL"); }
});

test("a line that ends is replaced at once and comes back", async () => {
  for (const index of [0, 1] as const) {
    lines[index]?.kill("SIGKILL");
    // While the port closes an answer can be unclear. The page asks again with
    // the same ID, and here it must never have run before.
    const from = Date.now();
    await until("it is accepted", async () => await ask(index === 0 ? "/v1/commands" : "/v1/uploads/a", write(`ended-${index}`)) === 200);
    // Far below the 25 s of a line that only stands still. The other lanes of a landing run beside this.
    assert.ok(Date.now() - from < 10_000, `${Date.now() - from} ms`);
    assert.equal(count(`ended-${index}`), 1);
    await sleep(3000);
    await both();
  }
});

test("a line that stands still is replaced, and the write on it runs at most once", async () => {
  const line = lines[0];
  line?.kill("SIGSTOP");
  const one = stand.phone();
  const from = Date.now();
  const stuck = one.ask("/v1/commands", { "idempotency-key": "still" }, write("still"));
  await until("calls take the other line", async () => await ask("/v1/me") === 200, 25_000);
  const moved = Date.now() - from;
  // sshd gives the dead line up, which frees its port for the next one.
  const end = await stuck;
  const noticed = Date.now() - from;
  assert.ok(noticed < 35_000, `given up after ${noticed} ms`);
  assert.ok([502, 503].includes(end.status) && end.headers["matrix-ledger"] === undefined, String(end.status));
  line?.kill("SIGCONT"); line?.kill("SIGKILL");
  await sleep(3000);
  await both();
  assert.ok(count("still") <= 1);
  one.end();
  console.log(`  on the other line after ${moved} ms, the line given up after ${noticed} ms`);
});

test("without both lines the gateway says so, and serves again when they are back", async () => {
  over = true;
  for (const line of lines) line?.kill("SIGKILL");
  await until("it says so", async () => await ask("/v1/me") === 503 || await ask("/v1/me") === 502);
  over = false;
  keep(0); keep(1);
  await both();
});

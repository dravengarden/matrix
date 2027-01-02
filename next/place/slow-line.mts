// The gateway as it is installed, for stand.sh: four lines of a real ssh to a real
// sshd, a door to each of the two exits, the programs beside it, and a collector.
// SIGUSR1 takes way a away and brings it back, SIGHUP both, SIGUSR2 the timings.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { appendFileSync, chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { get } from "node:http";
import { get as getSafe } from "node:https";
import type { Server, Socket } from "node:net";
import { join } from "node:path";
import { Collector, here, lineArgs, need, sleep, socksDoor, sshdRules } from "./stand.mts";

const dir = join(need("STAND"), "place"), out = need("OUT"), name = "service.invalid";
const edge = "10.9.4.1:443", door = 2222;
const state = join(dir, "state");
mkdirSync(state, { recursive: true });
for (const key of ["host", "user"]) {
  execFileSync(need("SSH_KEYGEN"), ["-q", "-t", "ed25519", "-N", "", "-f", join(dir, key)]);
  chmodSync(join(dir, key), 0o600);
}
writeFileSync(join(dir, "known_hosts"), `matrix-service ${readFileSync(join(dir, "host.pub"), "utf8")}`);
const person = need("PERSON");
writeFileSync(join(dir, "sshd"), sshdRules(person, join(dir, "user.pub"), edge, `Port ${door}\nListenAddress 10.9.4.1\nListenAddress 10.9.4.3\nHostKey ${dir}/host`));
const all = new Set<ChildProcess>();
let over = false;
function keep(what: string, program: string, args: string[], env: NodeJS.ProcessEnv = {}, every = 2000): void {
  if (over) return;
  const child = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, XDG_DATA_HOME: dir, XDG_CONFIG_HOME: dir, ...env } });
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (data: Buffer) => appendFileSync(join(out, "place.log"), `${what}: ${data.toString()}`));
  all.add(child);
  child.once("exit", () => {
    all.delete(child);
    const again = (): void => { if (existsSync(join(state, "no-way"))) setTimeout(again, 1000); else keep(what, program, args, env, every); };
    if (!stopped.has(what)) setTimeout(what === "gateway" ? again : () => keep(what, program, args, env, every), every);
  });
}
const stopped = new Set<string>();
// sshd of a plain user, as root has no other users in here.
keep("sshd", "nsenter", ["-t", need("NEAR"), "-n", "unshare", "-U", `--map-user=${need("PERSON_ID")}`, need("SSHD"), "-D", "-e", "-f", join(dir, "sshd")]);

const held = { a: new Set<Socket>(), b: new Set<Socket>() };
const doors: Record<"a" | "b", Server> = { a: socksDoor(held.a), b: socksDoor(held.b) };
const read = (file: string): Record<string, string> => Object.fromEntries(readFileSync(join(here, file), "utf8").split("\n").filter((line) => /^[A-Z]/.test(line)).map((line) => line.split(/=(.*)/s).slice(0, 2)));
const node = process.env["NODE"] !== undefined, service = "127.0.0.1:7604";
const env = { ...read("lines.env"), ...(node ? { PLACE_ANSWERS: "node", PLACE_NODE: service } : {}), PLACE_STATE: state, PLACE_PID: join(dir, "pid"), PLACE_COLLECTOR: join(dir, "ingest.sock"), PLACE_PAGE: join(need("STAND"), "place-page"),
  PLACE_NAME: name, PLACE_CA: join(need("STAND"), "cert.pem") };
doors.a.listen(7601, "127.0.0.1"); doors.b.listen(7602, "127.0.0.1");
for (const line of ["a-calls", "a-long", "b-calls", "b-long"]) {
  const { LISTEN = "", PROXY = "" } = read(`line-${line}.env`);
  keep(line, need("SSH"), ["-p", String(door), ...lineArgs({ known: join(dir, "known_hosts"), key: join(dir, "user"), proxy: PROXY, listen: LISTEN, edge, user: `${person}@${line.startsWith("a") ? "10.9.4.1" : "10.9.4.3"}` })]);
}
keep("prefer", need("PYTHON"), ["-I", "-B", join(here, "prefer.py")], env);
keep("gateway", need("CADDY"), ["run", "--adapter", "caddyfile", "--config", join(here, "Caddyfile"), "--pidfile", join(dir, "pid")], {
  ...env, PLACE_ADDRESS: `https://${name}`, PLACE_BIND: "10.9.3.1", PLACE_FROM: "10.9.3.0/24",
  PLACE_CERT: join(need("STAND"), "cert.pem"), PLACE_KEY: join(need("STAND"), "key.pem"), SERVICE_TRUST: `tls_trust_pool file ${join(need("STAND"), "cert.pem")}`,
}, 1000);

// NODE=1: the same service once more, beside the gateway, with a copy of its own.
if (node) {
  const own = join(need("STAND"), "node"), main = join(need("STAND"), "root/settings.json");
  mkdirSync(own);
  writeFileSync(join(own, "credential"), execFileSync(need("SERVICE"), ["credentials", main, "issue", "node", "stand"]));
  const settings = JSON.parse(readFileSync(main, "utf8")) as { signin: object };
  writeFileSync(join(own, "settings.json"), JSON.stringify({ ...settings, listen: service, ledger: join(own, "ledger"),
    signin: { ...settings.signin, state_dir: join(own, "auth") },
    role: { node: { main: "http://127.0.0.1:7603", credential: join(own, "credential") } } }));
  keep("node", need("SERVICE"), ["--config", join(own, "settings.json")]);
  const since = Date.now();
  for (;;) {
    if (Date.now() - since > 120_000) throw new Error("the node got no copy");
    // `fetch` names no host but that of the address.
    const health = await new Promise<string>((done) => get(`http://${service}/healthz`, { headers: { host: name } }, (reply) => { let text = ""; reply.on("data", (part) => { text += part; }).on("end", () => done(text)); }).on("error", () => done("")));
    if (health.includes('"copy":true')) break;
    await sleep(100);
  }
  console.log(`copy after ${Date.now() - since} ms`);
}

let collector: Collector | undefined;
let told = 0;
const flush = (): void => {
  const rows = collector?.rows.slice(told) ?? [];
  told += rows.length;
  if (rows.length > 0) appendFileSync(join(out, "vela.jsonl"), rows.map((row) => JSON.stringify(row) + "\n").join(""));
};
setInterval(flush, 500);
async function timings(on: boolean): Promise<void> {
  if (on) {
    rmSync(env.PLACE_COLLECTOR, { force: true });
    told = 0;
    collector = await new Collector(env.PLACE_COLLECTOR).open();
    stopped.delete("watch");
    keep("watch", need("PYTHON"), ["-I", "-B", join(here, "watch.py")], env);
  } else {
    flush();
    stopped.add("watch");
    for (const child of all) if (child.spawnargs.some((arg) => arg.endsWith("watch.py"))) child.kill("SIGKILL");
    await collector?.close();
    collector = undefined;
  }
  appendFileSync(join(out, "place.log"), `timings ${on ? "on" : "off"}\n`);
}
function turn(way: "a" | "b", on: boolean): void {
  if (on) doors[way].listen(way === "a" ? 7601 : 7602, "127.0.0.1");
  else { doors[way].close(); for (const one of held[way]) one.resetAndDestroy(); }
  appendFileSync(join(out, "place.log"), `way ${way} ${on ? "on" : "off"}\n`);
}
process.on("SIGUSR1", () => { turn("a", !doors.a.listening); });
process.on("SIGHUP", () => { const on = !doors.a.listening; turn("a", on); turn("b", on); });
process.on("SIGUSR2", () => void timings(collector === undefined));
process.on("SIGTERM", () => { over = true; flush(); for (const child of all) child.kill("SIGKILL"); process.exit(0); });
await timings(true);
// The first page is asked for once. It must not meet lines that are still dialling.
for (const since = Date.now();;) {
  if (Date.now() - since > 60_000) throw new Error("the gateway reaches no service");
  const status = await new Promise<number>((done) => getSafe("https://10.9.3.1/", { headers: { host: name }, servername: name, rejectUnauthorized: false }, (reply) => { reply.resume(); done(reply.statusCode ?? 0); }).on("error", () => done(0)));
  if (status === 200) break;
  await sleep(200);
}
writeFileSync(join(dir, "self"), String(process.pid));
while (!over) await sleep(1000);

// Small calls six times a second, a conversation every three seconds and live
// text, all at once. In the second half a large upload runs beside them.
import * as http2 from "node:http2";
import { readFileSync } from "node:fs";
const { WAY, LINES_, DOWN, UP, DELAY, CC, T } = process.env;
const sleep = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));
const session = http2.connect("https://127.0.0.1:9443", { ca: readFileSync(`${T}/crt`), servername: "service.test", settings: { initialWindowSize: 1 << 20 } });
// A browser cannot do this to one name and port. It shows what one shared connection costs.
const apart = process.env["APART"] === undefined ? session : http2.connect("https://127.0.0.1:9443", { ca: readFileSync(`${T}/crt`), servername: "service.test" });
const call = (path: string, body: string, on = session): Promise<number | undefined> => new Promise((done) => {
  const from = performance.now();
  const stream = on.request({ ":method": "POST", ":path": path, ":authority": "service.test:9443" });
  let status = 0;
  stream.on("response", (head) => { status = Number(head[":status"]); }); stream.resume(); stream.on("error", () => undefined);
  stream.on("close", () => done(status === 200 ? performance.now() - from : undefined)); stream.end(body);
});
const p = (rows: number[], q: number): number => Math.round(rows.toSorted((a, b) => a - b)[Math.min(rows.length - 1, Math.floor(q * rows.length))] ?? -1);
let small: number[] = [], pages: number[] = [], text: number[] = [], failed = 0;
const pending = new Set<Promise<unknown>>();
const track = (into: () => number[], path: string, body: string): void => {
  const rows = into();
  const one = call(path, body).then((ms) => { if (ms === undefined) failed++; else rows.push(ms); });
  pending.add(one); void one.finally(() => pending.delete(one));
};
for (let i = 0; i < 20 && await call("/call", "warm") === undefined; i++) await sleep(500);
await Promise.all(Array.from({ length: 4 }, () => call("/call", "warm")));
// A page opens its stream again when it ends, so this does too.
let reopened = 0;
const follow = (): void => {
  let rest = "";
  const live = session.request({ ":method": "POST", ":path": "/follow", ":authority": "service.test:9443" });
  live.on("error", () => undefined);
  live.on("data", (data: Buffer) => { const lines = (rest + data.toString()).split("\n"); rest = lines.pop() ?? ""; for (const line of lines) if (line.startsWith("{")) text.push(Date.now() - (JSON.parse(line) as { at: number }).at); });
  live.on("close", () => { reopened++; setTimeout(follow, 500); });
  live.end();
};
follow();
await sleep(3000); text = [];
const phase = async (load: string): Promise<void> => {
  for (let i = 0; i < 270; i++) { track(() => small, "/call", "c".repeat(700)); if (i % 20 === 0) track(() => pages, "/page", "{}"); await sleep(150); }
  await Promise.race([Promise.all(pending), sleep(20_000)]);
  console.log(JSON.stringify({ way: WAY, lines: Number(LINES_), down: Number(DOWN), up: Number(UP), rtt: 2 * Number(DELAY), apart: apart !== session, cc: CC, load, calls: small.length, failed,
    call: [p(small, .5), p(small, .95), p(small, .99)], page: [p(pages, .5), p(pages, .95)], text: [p(text, .5), p(text, .95), p(text, .99)], texts: text.length, reopened }));
  small = []; pages = []; text = []; failed = 0;
};
await phase("none");
const from = performance.now();
const upload = call("/upload", "u".repeat(10_000_000), apart).then((ms) => ms === undefined ? "failed" : Math.round(10_000 / ((performance.now() - from) / 1000)));
await phase("upload");
console.log(JSON.stringify({ way: WAY, lines: Number(LINES_), down: Number(DOWN), up: Number(UP), cc: CC, upload_kBps: await Promise.race([upload, sleep(60_000).then(() => "over 100 s")]) }));
process.exit(0);

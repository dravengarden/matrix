import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { after, afterEach, before, test } from "node:test";
import { answer, here, NAME, PAGE, type Phone, type Reply, sleep, Stand, until } from "./stand.mts";

let stand: Stand;
const phones: Phone[] = [];
const phone = (straight = false): Phone => { const made = stand.phone(straight); phones.push(made); return made; };
const write = (operation: string): string => JSON.stringify({ tag: "prompt", operation, text: "x" });
const count = (operation: string): number => stand.done.filter((name) => name === operation).length;
/** The word of the gateway alone: the service marks each of its answers. */
const ours = (reply: Reply | undefined): boolean => reply?.headers["matrix-place"] === "gz" && reply.headers["matrix-ledger"] === undefined && reply.status >= 400;
const cutLines = (): void => { for (const line of stand.lines) line.cut(); };
/** An answer comes back on the line for calls and on the long one. */
const good = async (): Promise<void> => {
  await until("the gateway passes", async () => {
    const one = stand.phone();
    const replies = await Promise.all([one.ask("/v1/me"), one.ask("/v1/watch")]);
    one.end();
    return replies.every((reply) => reply.status < 300);
  });
};
before(async () => { stand = await new Stand().start(); await good(); });
afterEach(async () => {
  for (const line of stand.lines) line.release();
  for (const one of phones.splice(0)) one.end();
  stand.handle = undefined;
  stand.near.limit = stand.far.limit = stand.long.limit = undefined;
});
after(() => stand.end());

test("an answer is the same as without the gateway", async () => {
  stand.handle = (_request, response) => {
    response.writeHead(200, { "content-type": "application/json", "matrix-ledger": "l", "matrix-version": "v", "set-cookie": "a=b; Secure", "content-length": "5" });
    response.end("12345");
  };
  const direct = await phone(true).ask("/v1/commands", { "matrix-reads": "order" }, write("same"));
  const through = await phone().ask("/v1/commands", { "matrix-reads": "order", "x-forwarded-for": "1.2.3.4" }, write("same"));
  assert.deepEqual(through.body, direct.body);
  const added = /^(access-control-|timing-allow-origin|matrix-place$|set-cookie$|vary$|date$|alt-svc$|via$|server$)/;
  const plain = (headers: object): object => Object.fromEntries(Object.entries(headers).filter(([name]) => !added.test(name)));
  assert.deepEqual(plain(through.headers), plain(direct.headers));
  // The place signs nobody in and nobody out.
  assert.equal(through.headers["set-cookie"], undefined);
  const [a, b] = stand.seen.slice(-2);
  // What the service decides by is the same too: the host, the page, the person.
  for (const name of ["host", "origin", "cookie", "content-type", "matrix-reads", "content-length"])
    assert.equal(b?.headers[name], a?.headers[name], name);
  assert.equal(b?.body, a?.body);
  assert.doesNotMatch(JSON.stringify(b?.headers), /1\.2\.3\.4/);
});

test("connections stand before anyone asks, and an answer needs no new one", async () => {
  await until("both lines", () => stand.lines.every((line) => line.open === 2));
  const before = stand.lines.map((line) => line.opened);
  const one = phone();
  const replies = await Promise.all(Array.from({ length: 24 }, () => one.ask("/v1/commands", {}, '{"tag":"list"}')));
  assert.ok(replies.every((reply) => reply.status === 200));
  // Longer than any idle limit between the two would be noticed here as well.
  await sleep(6000);
  assert.equal((await one.ask("/v1/watch")).status, 200);
  assert.deepEqual(stand.lines.map((line) => line.opened), before);
});

test("only the page of the service passes, and only to its API", async () => {
  const before = stand.seen.length;
  const one = phone();
  for (const [path, headers, status] of [
    ["/v1/me", { origin: "https://evil.test" }, 403],
    ["/", {}, 404], ["/auth/sign-in", {}, 404], ["/auth/sign-out", {}, 404], ["/healthz", {}, 404], ["/mcp", {}, 404], ["/api/machine/x", {}, 404], ["/v1/place", {}, 404], ["/v1/../auth/sign-in", {}, 404],
  ] as const) {
    const reply = await one.ask(path, headers);
    assert.equal(reply.status, status, path);
    assert.ok(ours(reply), path);
  }
  assert.equal(stand.seen.length, before);
});

test("the question of another name is answered here, also without the service", async () => {
  await stand.stopService();
  try {
    const reply = await phone().ask("/v1/commands", { ":method": "OPTIONS", "access-control-request-method": "POST", "access-control-request-headers": "content-type,matrix-reads,traceparent" });
    assert.equal(reply.status, 204);
    assert.equal(reply.headers["access-control-allow-origin"], PAGE);
    assert.equal(reply.headers["access-control-allow-credentials"], "true");
    assert.equal(reply.headers["access-control-allow-headers"], "content-type,matrix-reads,traceparent");
    assert.equal(reply.headers["access-control-max-age"], "7200");
    const evil = await phone().ask("/v1/commands", { ":method": "OPTIONS", origin: "https://evil.test" });
    assert.equal(evil.status, 403);
  } finally { await stand.startService(); await good(); }
});

test("the page can read every header that it looks for", async () => {
  const { headers } = await phone().ask("/v1/me");
  const shown = String(headers["access-control-expose-headers"]).split(", ");
  const read = new Set<string>();
  const look = (dir: string, depth = 0): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory() && depth < 6 && !/node_modules|fixture|tests?$/.test(entry.name)) look(join(dir, entry.name), depth + 1);
      if (entry.isFile() && /\.(ts|tsx)(\.overlay)?$/.test(entry.name) && !entry.name.includes(".test."))
        for (const [, name] of readFileSync(join(dir, entry.name), "utf8").matchAll(/headers\.(?:get|has)\(\s*"((?:x-)?matrix-[^"]+|etag|retry-after)"/gi))
          if (name !== undefined) read.add(name.toLowerCase());
    }
  };
  look(join(here, "../gui")); look(join(here, "../../web/src"));
  assert.ok(read.size >= 10, String(read.size));
  // Questions of the page and answers of the Machine stream, not of these calls.
  for (const name of read) assert.ok(shown.includes(name), `not shown to the page: ${name}`);
});

test("live text comes line by line", async () => {
  stand.handle = (_request, response) => {
    response.writeHead(200, { "content-type": "application/x-ndjson" });
    let n = 0;
    const timer = setInterval(() => { response.write(`{"n":${n++},"at":${Date.now()}}\n`); if (n === 20) { clearInterval(timer); response.end(); } }, 60);
  };
  const stream = phone().open("/v1/transcript/follow", {}, "{}");
  const late: number[] = [];
  stream.on("data", (data: Buffer) => { for (const line of data.toString().trim().split("\n")) late.push(Date.now() - (JSON.parse(line) as { at: number }).at); });
  const reply = await answer(stream);
  assert.ok(reply.whole);
  assert.equal(late.length, 20);
  assert.ok(Math.max(...late) < 250, `late by ${late.join(",")} ms`);
});

test("who leaves is gone at the service at once", async () => {
  for (const [path, body] of [["/v1/transcript/follow", "{}"], ["/v1/transcript", "{}"]] as const) {
    stand.handle = (_request, response) => { response.writeHead(200, { "content-type": "application/x-ndjson" }); response.write("{}\n"); };
    const stream = phone().open(path, {}, body);
    await new Promise((done) => stream.once("data", done));
    const seen = stand.seen.at(-1);
    stream.close(8);
    assert.ok(await until("the service hears of it", () => seen?.closed === true, 3000) < 1500);
  }
  // Also before there was any answer, and when the whole phone is gone.
  stand.handle = () => undefined;
  const silent = phone();
  const from = stand.seen.length;
  silent.open("/v1/transcript", {}, "{}");
  await until("the service has it", () => stand.seen.length > from);
  const seen = stand.seen.at(-1);
  silent.end();
  await until("the service hears of it", () => seen?.closed === true, 3000);
});

// The heart of it. A write is cut at every point of each leg.
for (const leg of ["near", "far"] as const)
  for (const way of ["up", "down"] as const)
    test(`a write that is cut on the ${leg} leg ${way} runs at most once and is never called done`, async () => {
      let carried = 0, unclear = 0;
      for (const at of [1, 20, 60, 120, 200, 400, 900, 2000, 6000]) {
        const operation = `${leg}-${way}-${at}`;
        const body = JSON.stringify({ tag: "prompt", operation, text: "y".repeat(5000) });
        stand.handle = (_request, response) => { response.writeHead(200, { "content-type": "application/json", "matrix-ledger": "l" }); response.end(JSON.stringify({ tag: "accepted", operation, rest: "z".repeat(5000) })); };
        const one = phone();
        await one.ask("/v1/me");
        const wires = leg === "far" ? stand.lines : [stand.near];
        for (const wire of wires) wire.limit = { [way]: at };
        const reply = await Promise.race([one.ask("/v1/commands", { "idempotency-key": operation }, body), sleep(12_000).then(() => undefined)]);
        for (const wire of wires) wire.limit = undefined;
        await sleep(150);
        assert.ok(count(operation) <= 1, `${operation} ran ${count(operation)} times`);
        carried += count(operation);
        if (reply !== undefined && reply.whole && reply.status === 200) {
          assert.equal(count(operation), 1, `${operation} was called done and never ran`);
          assert.match(reply.body.toString(), /accepted/);
        } else {
          unclear++;
          // Our own word for it, or a broken answer. Never one that looks like the service.
          if (reply?.whole === true) assert.ok(ours(reply), String(reply.status));
        }
        one.end();
        await good();
      }
      assert.ok(unclear > 0, "no cut hit the write");
      if (way === "down") assert.ok(carried > 0, "no write reached the service");
      // Nothing comes later either.
      await sleep(1500);
      for (const name of new Set(stand.done)) if (name.startsWith(`${leg}-`)) assert.ok(count(name) <= 1, name);
    });

test("half a write is none", async () => {
  const one = phone();
  const stream = one.open("/v1/commands", { "content-length": "5000" }, null);
  stream.write('{"tag":"prompt","operation":"half","text":"');
  const from = stand.seen.length;
  await sleep(300);
  one.end();
  await sleep(500);
  assert.equal(count("half"), 0);
  assert.ok(stand.seen.slice(from - 1).every((seen) => !seen.body.includes("half")));
});

test("an upload that is cut is not complete, and a whole one is byte for byte", async () => {
  const bytes = "u".repeat(3_000_000);
  let got = "";
  stand.handle = (_request, response, seen) => { got = createHash("sha256").update(seen.body).digest("hex"); response.writeHead(204).end(); };
  const whole = await phone().ask("/v1/uploads/abc", {}, bytes);
  assert.equal(whole.status, 204);
  assert.equal(got, createHash("sha256").update(bytes).digest("hex"));
  for (const leg of ["near", "far"] as const) {
    got = "";
    const one = phone();
    await one.ask("/v1/me"); got = "";
    (leg === "far" ? stand.long : stand.near).limit = { up: 1_000_000 };
    const reply = await one.ask("/v1/uploads/abc", {}, bytes);
    assert.ok(!reply.whole || ours(reply));
    assert.equal(got, "");
    await good();
  }
});

test("a stream ends when a leg is cut, without a clean end", async () => {
  for (const leg of ["near", "far"] as const) {
    stand.handle = (_request, response, seen) => {
      if (!seen.path.includes("follow")) { response.writeHead(200).end(); return; }
      response.writeHead(200, { "content-type": "application/x-ndjson" }); response.write("{}\n");
    };
    const stream = phone().open("/v1/transcript/follow", {}, "{}");
    const ended = answer(stream);
    await new Promise((done) => stream.once("data", done));
    const seen = stand.seen.findLast((row) => row.path.includes("follow"));
    if (leg === "far") cutLines(); else stand.near.cut();
    assert.equal((await ended).whole, false, leg);
    await until("the service hears of it", () => seen?.closed === true, 3000);
    await good();
  }
});

test("a large upload on a standing line holds up no call of the same phone", async () => {
  const one = phone();
  await one.ask("/v1/me");
  stand.long.stick();
  try {
    const upload = one.open("/v1/uploads/abc", {}, "u".repeat(8_000_000));
    await sleep(1500);
    const from = Date.now();
    const replies = await Promise.all(Array.from({ length: 6 }, (_, i) => one.ask("/v1/commands", {}, write(`beside-${i}`))));
    assert.ok(replies.every((reply) => reply.status === 200));
    assert.ok(Date.now() - from < 500, `${Date.now() - from} ms`);
    upload.close(8);
  } finally { stand.long.restore(); await good(); }
});

test("a line that refuses never saw the write, so the other one takes it at once", async () => {
  stand.far.close();
  // Both lines have been good for a while.
  await sleep(2500);
  const from = Date.now();
  const reply = await phone().ask("/v1/commands", {}, write("refused"));
  // The stand-in accepts and ends. A real closed port refuses; then it is 200.
  assert.ok(reply.status === 200 || ours(reply));
  assert.ok(Date.now() - from < 1000);
  await until("the other line has it", async () => (await phone().ask("/v1/commands", {}, write("refused-2"))).status === 200, 2000);
  assert.ok(count("refused") <= 1);
  stand.far.restore();
  await good();
});

test("a line that stands still is replaced by the other, and nothing on it is sent again", async () => {
  const one = phone();
  // A line that failed in the last two seconds is not the first choice.
  await sleep(2500);
  await one.ask("/v1/me");
  stand.far.stick();
  const stuck = one.ask("/v1/commands", { "idempotency-key": "stuck" }, write("stuck"));
  const from = Date.now();
  // Each answer may hang, so each question has its own end, as in the page.
  const answers = async (): Promise<boolean> => {
    const stream = one.open("/v1/me");
    const reply = await Promise.race([answer(stream), sleep(400).then(() => undefined)]);
    if (reply === undefined) stream.close(8);
    return reply?.status === 200;
  };
  await until("calls take the other line", answers, 20_000);
  const moved = Date.now() - from;
  assert.equal(count("stuck"), 0);
  stand.long.stick();
  await until("without a line it says so at once", async () => {
    const stream = one.open("/v1/me");
    const reply = await Promise.race([answer(stream), sleep(400).then(() => undefined)]);
    if (reply === undefined) stream.close(8);
    return ours(reply) && reply?.status === 503;
  }, 20_000);
  // The lines themselves notice after 15 s and end. Then the write is unclear.
  cutLines();
  const end = await stuck;
  assert.ok(!end.whole || ours(end));
  stand.far.restore(); stand.long.restore();
  const back = await until("it comes back", answers);
  assert.ok(back < 8000, `back after ${back} ms`);
  await sleep(500);
  assert.equal(count("stuck"), 0);
  console.log(`  on the other line after ${moved} ms, back after ${back} ms`);
});

test("each side starts again", async () => {
  await stand.stopService();
  const reply = await phone().ask("/v1/commands", {}, write("away"));
  assert.ok(reply.status >= 500);
  await stand.startService();
  await good();
  await stand.stop("edge");
  await until("the gateway says so", async () => ours(await phone().ask("/v1/me")));
  await stand.startEdge();
  await good();
  const one = phone();
  await one.ask("/v1/me");
  await stand.stop("gateway");
  assert.equal((await one.ask("/v1/me")).status, 0);
  await stand.startGateway();
  await good();
  assert.equal(count("away"), 0);
});

const resident = (): number => Number(/VmRSS:\s+(\d+)/.exec(readFileSync(`/proc/${stand.pid("gateway")}/status`, "utf8"))?.[1]) / 1024;
test("phones that do not read cost little, and the others go on", async () => {
  const before = resident();
  stand.handle = (_request, response, seen) => {
    if (!seen.path.includes("follow")) { response.writeHead(200).end(); return; }
    response.writeHead(200, { "content-type": "application/x-ndjson" });
    const fill = (): void => { while (response.write("w".repeat(65_536))); response.once("drain", fill); };
    fill();
  };
  for (let i = 0; i < 12; i++) phone().open("/v1/transcript/follow", {}, "{}").pause();
  await sleep(3000);
  const held = resident();
  const from = Date.now();
  assert.equal((await phone().ask("/v1/me")).status, 200);
  assert.ok(Date.now() - from < 5000, `${Date.now() - from} ms`);
  assert.ok(held < 128, `${held} MiB`);
  console.log(`  ${before.toFixed(0)} MiB before, ${held.toFixed(0)} MiB with 12 slow readers`);
});

test("the log tells route, times and sizes, and nothing of a person", async () => {
  await sleep(300);
  stand.log = "";
  const one = phone();
  await one.ask("/v1/commands", { "user-agent": "agent-words" }, write("op-in-log"));
  await one.ask("/v1/uploads/digest-in-path?token=in-query", {}, "text-in-body");
  await one.ask("/auth/way/enter?ticket=in-ticket");
  await one.ask("/v1/settings/name-in-path");
  // An answer that breaks is an error of the gateway, with a line of its own.
  stand.handle = (_request, response) => response.destroy();
  await one.ask("/v1/file?path=private-file");
  const rows = (): Record<string, unknown>[] => stand.log.split("\n").filter((line) => line.includes('"http.log.access')).map((line) => JSON.parse(line) as Record<string, unknown>);
  await until("five lines", () => rows().length >= 5);
  assert.deepEqual(rows().map((row) => row["route"]), ["/v1/commands", "/v1/uploads", "other", "other", "/v1/file"]);
  for (const name of ["status", "duration", "size"]) assert.equal(typeof rows()[0]?.[name], "number", name);
  for (const secret of ["very-secret", "op-in-log", "digest-in-path", "in-query", "in-ticket", "text-in-body", "agent-words", "name-in-path", "private-file", "remote_ip", NAME])
    assert.ok(!stand.log.includes(secret), secret);
});

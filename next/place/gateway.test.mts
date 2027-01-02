import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer as createHttp } from "node:http";
import { createServer as createNet } from "node:net";
import { connect as tls } from "node:tls";
import { readFileSync, writeFileSync } from "node:fs";
import { brotliCompressSync, brotliDecompressSync } from "node:zlib";
import { join } from "node:path";
import { after, afterEach, before, test } from "node:test";
import { answer, Collector, free, here, NAME, type Phone, type Reply, type Row, sleep, Stand, until } from "./stand.mts";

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
before(async () => { stand = new Stand(); stand.watch = `127.0.0.1:${await free()}`; await stand.start(); await good(); });
afterEach(async () => {
  for (const line of stand.lines) line.release();
  for (const one of phones.splice(0)) one.end();
  stand.handle = undefined;
  for (const wire of [stand.near, ...stand.lines]) { wire.limit = undefined; wire.delay = 0; wire.rate = undefined; }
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
  const added = /^(matrix-place$|date$|alt-svc$|via$|server$)/;
  const plain = (headers: object): object => Object.fromEntries(Object.entries(headers).filter(([name]) => !added.test(name)));
  assert.deepEqual(plain(through.headers), plain(direct.headers));
  // A sign-in works here as it does there.
  assert.deepEqual(through.headers["set-cookie"], ["a=b; Secure"]);
  const [a, b] = stand.seen.slice(-2);
  // What the service decides by is the same too: the host, the page, the person.
  for (const name of ["host", "origin", "cookie", "content-type", "matrix-reads", "content-length"])
    assert.equal(b?.headers[name], a?.headers[name], name);
  assert.equal(b?.body, a?.body);
  assert.doesNotMatch(JSON.stringify(b?.headers), /1\.2\.3\.4/);
});

test("connections stand before anyone asks, and an answer needs no new one", async () => {
  await until("all lines", () => stand.lines.every((line) => line.open >= 2));
  const before = stand.lines.map((line) => line.opened);
  const one = phone();
  const replies = await Promise.all(Array.from({ length: 24 }, () => one.ask("/v1/commands", {}, '{"tag":"list"}')));
  assert.ok(replies.every((reply) => reply.status === 200));
  // Longer than any idle limit between the two would be noticed here as well.
  await sleep(6000);
  assert.equal((await one.ask("/v1/watch")).status, 200);
  assert.deepEqual(stand.lines.map((line) => line.opened), before);
});

test("the page, the sign-in and the calls pass, and the ways of programs do not", async () => {
  const one = phone();
  for (const path of ["/", "/sw.js", "/auth/sign-in", "/auth/callback?code=x&state=y", "/v1/me", "/some/page", "/icon.png"]) {
    const reply = await one.ask(path);
    assert.equal(reply.status, 200, path);
    assert.equal(stand.seen.at(-1)?.path, path);
    assert.equal(stand.seen.at(-1)?.headers["matrix-place"], "gz");
    assert.equal(reply.headers["matrix-place"], "gz");
  }
  const before = stand.seen.length;
  for (const path of ["/mcp", "/mcp/x", "/api/machine/connect", "/accounts/a/v1/me", "/healthz", "/v1/link-report", "/v1/../mcp", "//mcp", "/%6dcp"]) {
    const reply = await one.ask(path);
    assert.equal(reply.status, 404, path);
    assert.ok(ours(reply), path);
  }
  assert.equal(stand.seen.length, before);
  // The service decides who asks: another origin and a token of a program reach it, or not.
  await one.ask("/v1/me", { origin: "https://evil.test", authorization: "Bearer very-secret" });
  assert.equal(stand.seen.at(-1)?.headers.origin, "https://evil.test");
  assert.equal(stand.seen.at(-1)?.headers.authorization, undefined);
  // What a node and its main say to each other never comes from a phone. Its
  // address is the one that the gateway saw, and the edge adds the one it saw.
  const inside = { "matrix-node": "node:a.b", "matrix-state": "{}", "matrix-answer": "1", "matrix-read": "1" };
  for (const path of ["/", "/v1/me", "/v1/watch", "/auth/sign-in"]) {
    await one.ask(path, { ...inside, "matrix-device": "100.64.0.9", "x-forwarded-for": "100.64.0.9" });
    const got = stand.seen.at(-1)?.headers ?? {};
    for (const name of Object.keys(inside)) assert.equal(got[name], undefined, `${path} ${name}`);
    assert.equal(got["matrix-device"], "127.0.0.1", path);
  }
  await phone(true).ask("/v1/me", { "x-forwarded-for": "100.64.0.9" });
  assert.equal(stand.seen.at(-1)?.headers["x-forwarded-for"], "127.0.0.1");
});

test("a device that is not named gets no answer at all", async () => {
  const ask = (from: string, path: string): Promise<string> => new Promise((done) => {
    let text = "";
    const line = tls({ host: "127.0.0.1", port: stand.gatewayPort, localAddress: from, servername: NAME, ca: readFileSync(join(stand.dir, `${NAME}.crt`)), ALPNProtocols: ["http/1.1"] });
    line.on("secureConnect", () => line.write(`GET ${path} HTTP/1.1\r\nHost: ${NAME}\r\nConnection: close\r\n\r\n`));
    line.on("data", (part: Buffer) => { text += part.toString(); }); line.on("error", () => undefined); line.on("close", () => done(text));
  });
  assert.match(await ask("127.0.0.1", "/v1/me"), /^HTTP\/1\.1 200/);
  const before = stand.seen.length;
  for (const path of ["/", "/v1/me", "/v1/watch", "/assets/none-12345678.js", "/mcp"]) assert.equal(await ask("127.0.0.2", path), "", path);
  assert.equal(stand.seen.length, before);
});

test("parts of the page come from here, and from the service when they are missing", async () => {
  const text = "let part = 1;\n".repeat(400);
  writeFileSync(join(stand.page, "assets/part-12345678.js"), text);
  writeFileSync(join(stand.page, "assets/part-12345678.js.br"), brotliCompressSync(text));
  writeFileSync(join(stand.page, "outside.txt"), "x");
  const before = stand.seen.length;
  const one = phone();
  const plain = await one.ask("/assets/part-12345678.js");
  assert.equal(plain.body.toString(), text);
  assert.match(String(plain.headers["content-type"]), /javascript/);
  assert.equal(plain.headers["cache-control"], "public, max-age=31536000, immutable");
  assert.equal(plain.headers["x-content-type-options"], "nosniff");
  const packed = await one.ask("/assets/part-12345678.js", { "accept-encoding": "br" });
  assert.equal(packed.headers["content-encoding"], "br");
  assert.equal(brotliDecompressSync(packed.body).toString(), text);
  assert.equal(stand.seen.length, before);
  for (const path of ["/assets/other-12345678.js", "/assets/../outside.txt", "/assets/", "/outside.txt"]) {
    await one.ask(path);
    assert.notEqual(stand.seen.length, before, path);
  }
  // The page found this one wrong and asks past it.
  const asked = stand.seen.length;
  await one.ask("/assets/part-12345678.js?from=service");
  assert.equal(stand.seen.length, asked + 1);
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
    (leg === "far" ? stand.aLong : stand.near).limit = { up: 1_000_000 };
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
  stand.aLong.stick();
  try {
    const upload = one.open("/v1/uploads/abc", {}, "u".repeat(8_000_000));
    await sleep(1500);
    const from = Date.now();
    const replies = await Promise.all(Array.from({ length: 6 }, (_, i) => one.ask("/v1/commands", {}, write(`beside-${i}`))));
    assert.ok(replies.every((reply) => reply.status === 200));
    assert.ok(Date.now() - from < 500, `${Date.now() - from} ms`);
    upload.close(8);
  } finally { stand.aLong.restore(); await good(); }
});

test("a line that refuses never saw the write, so the other one takes it at once", async () => {
  stand.aCalls.close();
  // Both lines have been good for a while.
  await sleep(2500);
  const from = Date.now();
  const reply = await phone().ask("/v1/commands", {}, write("refused"));
  // The stand-in accepts and ends. A real closed port refuses; then it is 200.
  assert.ok(reply.status === 200 || ours(reply));
  assert.ok(Date.now() - from < 1000);
  await until("the other line has it", async () => (await phone().ask("/v1/commands", {}, write("refused-2"))).status === 200, 2000);
  assert.ok(count("refused") <= 1);
  stand.aCalls.restore();
  await good();
});

test("a line that stands still is replaced by the other, and nothing on it is sent again", async () => {
  const one = phone();
  // A line that failed in the last two seconds is not the first choice.
  await sleep(2500);
  await one.ask("/v1/me");
  stand.aCalls.stick();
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
  stand.bCalls.stick();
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
  stand.aCalls.restore(); stand.bCalls.restore();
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

// The timings: real datagrams to the real program, and a made-up collector.
const startWatch = (collector: string): ChildProcess => spawn(process.env["PYTHON"] ?? "python3", ["-I", "-B", join(here, "watch.py")],
  { stdio: "inherit", env: { ...process.env, ...stand.lineEnv, PLACE_WATCH: stand.watch, PLACE_COLLECTOR: collector } });

test("a request is measured in its parts, with its trace, and tells nothing of a person", async () => {
  const collector = await new Collector(join(stand.dir, "ingest.sock")).open();
  const watch = startWatch(collector.path);
  try {
    await sleep(700);
    const one = phone();
    const trace = "0af7651916cd43dd8448eb211c80319c", span = "b7ad6b7169203331";
    for (const line of stand.lines) line.delay = 60;
    stand.handle = (_request, response) => { setTimeout(() => { response.writeHead(200, { "set-cookie": "__Host-session=new-secret" }).end("w".repeat(5000)); }, 100); };
    await one.ask("/v1/commands", { "user-agent": "agent-words (iPhone; x)", traceparent: `00-${trace}-${span}-01` }, write("op-in-log"));
    for (const line of stand.lines) line.delay = 0;
    stand.handle = undefined;
    await one.ask("/v1/uploads/digest-in-path?token=in-query", { traceparent: "00-in-header" }, "text-in-body");
    await one.ask("/auth/callback?code=in-code&state=in-state");
    await one.ask("/v1/settings/name-in-path");
    await one.ask("/name-in-page?q=in-query");
    stand.handle = () => undefined;
    const left = one.open("/v1/transcript/follow", {}, "{}");
    await sleep(200); left.close(8); await sleep(100);
    // An answer that breaks is an error of the line.
    stand.handle = (_request, response) => response.destroy();
    await one.ask("/v1/file?path=private-file");
    const asked = (): Row[] => collector.rows.filter((row) => row.event === "gateway.request");
    await until("seven rows", () => asked().length >= 7);
    assert.deepEqual(asked().map((row) => [row["http.route"], row["outcome"], row["line"]]), [
      ["/v1/commands", "ok", "a_calls"], ["/v1/uploads", "ok", "a_long"], ["/auth/callback", "ok", "a_calls"], ["/v1/settings", "ok", "a_calls"],
      ["other", "ok", "a_calls"], ["/v1/transcript/follow", "aborted", "a_long"], ["/v1/file", "failed", "a_long"]]);
    const [first] = asked();
    assert.ok(first);
    assert.equal(first["trace"], trace); assert.equal(first["span"], span); assert.equal(first["device"], "iphone"); assert.equal(first["bytes"], 5000);
    // Two times 60 ms of line and 100 ms of service.
    for (const name of ["first_byte_ms", "duration_ms"]) assert.ok(Number(first[name]) >= 215 && Number(first[name]) < 600, `${name} ${first[name]}`);
    for (const name of ["phone_ms", "line_wait_ms"]) assert.ok(Number(first[name]) >= 0 && Number(first[name]) < 50, `${name} ${first[name]}`);
    for (const secret of ["secret", "op-in-log", "digest-in-path", "in-query", "in-code", "in-state", "in-header", "text-in-body", "agent-words", "name-in-", "private-file"])
      for (const [where, text] of [["rows", collector.raw], ["log", stand.log]] as const) assert.ok(!text.includes(secret), `${secret} in ${where}`);
    for (const address of ["127.0.0.1", NAME]) assert.ok(!collector.raw.includes(address), address);
  } finally { watch.kill("SIGKILL"); await collector.close(); }
});

test("without the node beside it the service answers, and nothing is sent twice", async () => {
  const port = await free();
  stand.node = `127.0.0.1:${port}`;
  await stand.stop("gateway");
  await stand.startGateway();
  const took: string[] = [];
  // It takes every question and breaks off before an answer.
  const node = createHttp((request, response) => {
    if (request.url === "/healthz") { response.end(request.headers.host === NAME ? health : ""); return; }
    took.push(`${request.method ?? ""} ${request.url ?? ""}`);
    request.resume().on("end", () => { if (broken) request.socket.destroy(); else response.end("node"); });
  });
  let broken = false, health = `{"node":true,"copy":false}`;
  try {
    await good();
    const one = phone();
    for (const path of ["/", "/auth/sign-in", "/v1/me"]) assert.equal((await one.ask(path)).status, 200, path);
    assert.equal((await one.ask("/v1/commands", {}, write("no-node"))).status, 200);
    assert.equal(count("no-node"), 1);
    await new Promise<void>((done) => node.listen(port, "127.0.0.1", done));
    await until("the node answers", async () => (await one.ask("/v1/me")).body.toString() === "node");
    // Without a way the gateway stays open only beside a node with its copy.
    const asks = (): Promise<string> => new Promise((done) => {
      const program = spawn("python3", ["-Bc", "import sys; sys.path.insert(0, sys.argv[1]); import prefer; print(prefer.there(sys.argv[2], sys.argv[3]))", here, `127.0.0.1:${port}`, NAME]);
      let said = ""; program.stdout.on("data", (part: Buffer) => { said += part.toString(); }); program.on("close", () => done(said.trim()));
    });
    assert.equal(await asks(), "False");
    health = `{"node":true,"copy":true}`;
    assert.equal(await asks(), "True");
    broken = true;
    const before = took.length;
    assert.ok(ours(await one.ask("/v1/commands", {}, write("half"))));
    assert.equal(count("half"), 0);
    assert.deepEqual(took.slice(before), ["POST /v1/commands"]);
    // A read has nothing to repeat.
    assert.equal((await one.ask("/v1/me")).status, 200);
  } finally {
    node.closeAllConnections(); node.close();
    stand.node = undefined;
    await stand.stop("gateway"); await stand.startGateway(); await good();
  }
});

test("without timings, and with a program or collector that stands still, calls are as fast", async () => {
  const one = phone();
  const quick = async (): Promise<number> => {
    const took: number[] = [];
    for (let i = 0; i < 300; i++) { const from = performance.now(); assert.equal((await one.ask("/v1/me")).status, 200); took.push(performance.now() - from); }
    return took.toSorted((a, b) => a - b)[285] ?? 0;
  };
  // The port is closed; then the program is there and reads nothing; then the collector answers nothing.
  const off = await quick();
  const watch = startWatch(join(stand.dir, "nobody.sock"));
  await sleep(700);
  const away = await quick();
  watch.kill("SIGSTOP");
  const stuck = await quick();
  watch.kill("SIGCONT"); watch.kill("SIGKILL");
  const silent = createNet(() => undefined);
  await new Promise<void>((done) => silent.listen(join(stand.dir, "silent.sock"), done));
  const other = startWatch(join(stand.dir, "silent.sock"));
  await sleep(700);
  const mute = await quick();
  other.kill("SIGKILL"); silent.close();
  console.log(`  95 % of calls within ${[off, away, stuck, mute].map((ms) => ms.toFixed(1)).join(", ")} ms: off, no collector, program stands still, collector silent`);
  for (const ms of [off, away, stuck, mute]) assert.ok(ms < 50, String(ms));
});

import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { expect, jest, test } from "bun:test";
import { Service } from "./service.ts";
import { prepare, Attachments } from "./uploads.ts";
import { policy } from "./link.ts";

const table = {
  min: 0, max: 2, weak_ms: 250, fast_ms: 80, weak_bps: 150000, fast_bps: 1000000,
  weak: { frames: 32, timeout_ms: 30000 },
  ordinary: { frames: 64, timeout_ms: 20000 },
  fast: { frames: 128, timeout_ms: 15000 },
};
test("passive observations need sustained improvement and obey bounds", () => {
  const link = policy({ link_v2: table });
  if (link === undefined) throw new Error("bad policy");
  link.observe(300, 50);
  expect(Number(link.step.frames)).toBe(64);
  link.observe(500, 32000);
  expect(Number(link.step.frames)).toBe(32);
  expect(link.weak).toBe(true);
  for (let i = 0; i < 3; i++) link.observe(10, 100);
  expect(Number(link.step.frames)).toBe(32);
  link.observe(10, 100);
  expect(Number(link.step.frames)).toBe(64);
  expect(link.weak).toBe(false);
  link.failed();
  expect(Number(link.step.frames)).toBe(32);
  const fixed = policy({ link_v2: { ...table, min: 2 } });
  if (fixed === undefined) throw new Error("bad policy");
  fixed.failed();
  expect(Number(fixed.step.frames)).toBe(128);
});

test("only redundant notices in the same batch collapse, never across a heartbeat", async () => {
  for (const enabled of [false, true]) {
    const service = new Service(async () => new Response(
      '{}\n{"session":"n-a"}\n{"session":"n-a"}\n{"session":"n-b"}\n{}\n{"session":"n-b"}\n',
    ));
    service.configure(enabled ? { link_v2: table } : {});
    const rows = await Array.fromAsync(service.watch(new AbortController().signal));
    expect(rows).toEqual([null, "n-a", ...(enabled ? [] : ["n-a"]), "n-b", null, "n-b"]);
  }
});

test("a confirmed upload survives reconnect only in the same enabled page cache", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (file === undefined) throw new Error("missing image");
  let reads = 0;
  const cache = new Attachments();
  const connect = (on: boolean) => {
    const service = new Service(async (_, init) => {
      if (init.method === "PUT")
        return Response.json({ digest: file.part.digest, bytes: 3, media: file.media });
      const headers = new Headers(init.headers);
      if (headers.has("if-none-match")) {
        expect(headers.get("matrix-session")).toBe("n-a");
        return new Response(null, { status: 304, headers: { "content-type": file.media } });
      }
      reads++;
      return new Response(file.bytes, { headers: { "content-type": file.media } });
    }, cache);
    service.configure(on ? { link_v2: table } : {});
    return service;
  };
  expect(await connect(true).upload("n-a", file)).toBe(true);
  expect((await connect(true).attachment("n-a", file.part))["data"]).toBe("AQID");
  expect(reads).toBe(0);
  await connect(false).attachment("n-a", file.part);
  expect(reads).toBe(1);
  await connect(true).attachment("n-b", file.part);
  expect(reads).toBe(2);
  cache.close();
  await expect(connect(true).attachment("n-a", file.part)).rejects.toThrow("Signed out");
});

test("bad offers stay off, fixed limits size the visible and older windows", async () => {
  const limits: number[] = [];
  const service = new Service(async (_, init) => {
    if (typeof init.body !== "string") throw new Error("Expected a JSON request");
    const body: unknown = JSON.parse(init.body);
    if (typeof body === "object" && body !== null && "limit" in body)
      limits.push(Number(body.limit));
    return Response.json({ first: 0, last: 0, events: [] });
  });
  for (const link of [undefined, { ...table, min: 2, max: 0 }, { ...table, max: 0 }]) {
    service.configure({ link_v2: link });
    await service.transcript("n-a", {});
  }
  await service.transcript("n-a", { after: 0 });
  await service.transcript("n-a", { before: 1 });
  expect(limits).toEqual([128, 128, 32, 128, 32]);
});

test("failed writes are never retried by the policy", async () => {
  let calls = 0;
  const service = new Service(async () => {
    calls++;
    throw new Error("cut");
  });
  service.configure({ link_v2: table });
  const result = await service.command({ tag: "prompt", session: "n-a", operation: "once", text: "one" });
  expect(result.tag).toBe("unknown");
  expect(calls).toBe(1);
});

test("cached bytes need fresh permission and a matching whole digest", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (file === undefined) throw new Error("missing file");
  for (const status of [401, 403, 404, 206, 200, 304]) {
    const cache = new Attachments();
    cache.remember("n-a", { ...file, bytes: new Uint8Array([3, 2, 1]) });
    const service = new Service(async () => new Response(status === 304 ? null : new Uint8Array([2, 1]), {
      status, headers: { "content-type": file.media },
    }), cache);
    service.configure({ link_v2: table });
    await expect(service.attachment("n-a", file.part)).rejects.toThrow();
  }
});

test("sign-out drops in-flight data and queued reads cannot repopulate storage", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (file === undefined) throw new Error("missing file");
  const cache = new Attachments();
  const pending = Promise.withResolvers<Response>();
  let calls = 0;
  const service = new Service(async () => {
    calls++;
    return pending.promise;
  }, cache);
  service.configure({ link_v2: table });
  const reads = Promise.allSettled(Array.from({ length: 8 }, (_, i) => service.attachment("n-" + String(i % 4), file.part)));
  await Promise.resolve();
  cache.close();
  pending.resolve(new Response(file.bytes, { headers: { "content-type": file.media } }));
  expect((await reads).every((r) => r.status === "rejected")).toBe(true);
  expect(calls).toBe(4);
  expect(() => cache.remember("n-a", file)).toThrow();
  expect(new Attachments().read("n-a", file.part.digest)).toBeUndefined();
});

test("the page evicts at 32 objects or eight MiB", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (file === undefined) throw new Error("missing file");
  const cache = new Attachments();
  for (let i = 0; i <= 32; i++) cache.remember(String(i), file);
  expect(cache.read("0", file.part.digest)).toBeUndefined();
  expect(cache.read("1", file.part.digest)).toBeDefined();
  cache.remember("large", { ...file, bytes: new Uint8Array(8388608) });
  expect(cache.read("32", file.part.digest)).toBeUndefined();
  expect(cache.read("large", file.part.digest)).toBeDefined();
});

test("no logging of request data in link, transport or transfer code", async () => {
  for (const path of [
    "link.ts", "service.ts", "uploads.ts",
    "../crates/service/src/host/link.rs", "../crates/service/src/host/transfers.rs",
    "../crates/service/src/join/transfer.rs", "../crates/service/src/join/uploads.rs",
  ]) {
    const source = await Bun.file(new URL(path, import.meta.url)).text();
    expect(source).not.toMatch(/console\s*[.[]|\b(?:e?print(?:ln)?|dbg|trace|debug|info|warn|error)!\s*\(/);
  }
});

test("busy refusal under the scoped offer retries only the same ID with a bound", async () => {
  let posts = 0;
  const line = new Matrix(new Service(async (_, init) => {
    if (typeof init.body === "string" && init.body.includes('"tag":"list"')) return Response.json({tag:"listing",sessions:[]});
    posts++;
    return Response.json({
      tag:"error", field:"session", value:"n-one",
      rule:"not accepted: session busy, retry with the same operation ID",
    }, { status:409 });
  }), undefined, 10000, 0);
  await line.connect(() => {}, { link_v2: table });
  await line.receive({type:"submit", session_id:"n-one", cmid:"once",text:"hello"});
  expect(posts).toBe(11);
});

const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
if (file === undefined) throw new Error();

function requestTag(body: unknown): unknown {
  if (typeof body !== "string") throw new Error("Expected a JSON request");
  const parsed: unknown = JSON.parse(body);
  if (typeof parsed !== "object" || parsed === null || !("tag" in parsed)) throw new Error("Missing tag");
  return parsed.tag;
}
test("right cached bytes stay closed on 401/403/404/429", async () => {
  for (const status of [401, 403, 404, 429, 500]) {
    const cache = new Attachments(); cache.remember("n-a", file);
    const s = new Service(async () => new Response(null, { status, headers: { "content-type": file.media } }), cache);
    s.configure({ link_v2: table });
    await expect(s.attachment("n-a", file.part)).rejects.toThrow();
  }
});
const summary = { session: "n-a", title: "t", provider: "codex", created_ms: 1, changed_ms: 2, last: 0, activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" } };
for (const state of [{ tag: "kept", reason: "stopped" }, { tag: "waiting", reason: {tag: "unavailable", reason: "offline"} }])
for (const status of [200, 403, 404, 429]) test(state.tag + " picture GET " + status, async () => {
  const s = new Service(async (path, init) => {
    if (path.startsWith("/v1/uploads/")) return new Response(status === 200 ? file.bytes : null, { status, headers: { "content-type": file.media } });
    if (path === "/v1/transcript") return Response.json({ first: 0, last: 0, events: [] });
    const tag = requestTag(init.body);
    if (tag === "list") return Response.json({ tag: "listing", sessions: [summary] });
    return Response.json({ tag: "record", summary, items: [{ prompt: "p", text: "look", content: [file.part], state }] });
  });
  const m = new Matrix(s, undefined, 10, 0); await m.connect(() => {}, { link_v2: table, uploads: true });
  const page = JSON.stringify(await m.bootstrap("n-a"));
  expect(page).toContain('"text":"look"');
  expect(page.includes("AQID")).toBe(status === 200);
  expect(page.includes("Attachment unavailable")).toBe(status !== 200);
});

for (const failures of [1, 3]) test("only hash PUT repeats after " + failures + " cuts", async () => {
  const puts: string[] = [];
  let prompts = 0;
  const m = new Matrix(new Service(async (path, init) => {
    if (init.method === "PUT") {
      puts.push(path);
      expect(init.body).toEqual(file.bytes);
      if (puts.length <= failures) throw new Error("cut");
      return Response.json({digest:file.part.digest, bytes:3, media:file.media});
    }
    const tag = requestTag(init.body);
    if (tag === "list") return Response.json({tag:"listing",sessions:[]});
    if (tag === "prompt") prompts++;
    throw new Error("lost answer");
  }), undefined, 10, 0);
  await m.connect(() => {}, {link_v2:table, uploads:true});
  await m.receive({type:"submit", session_id:"n-a", cmid:"once", text:"look",
    content:[{type:"image",mimeType:"image/png",data:"AQID"}]});
  expect(puts).toEqual(Array<string>(Math.min(3, failures + 1)).fill("/v1/uploads/" + file.part.digest));
  expect(prompts).toBe(failures === 1 ? 1 : 0);
});

test("a file picked in the original composer occupies its named inline slot", async () => {
  const text = "read attachment\n![sample.txt](matrix-att:f)";
  const block = {
    type: "resource",
    resource: { uri: "attachment:///sample.txt", mimeType: "text/plain", text: "example" },
  };
  const prefix = { type: "text", text: "read attachment\n" };
  const parts = await prepare([prefix, block], text);
  expect(parts.map(({ part }) => part)).toMatchObject([{ type: "file", name: "sample.txt" }]);
  expect(new TextDecoder().decode(parts[0]?.bytes)).toBe("example");
  await expect(prepare([prefix], text)).rejects.toThrow("Incomplete prompt");
  await expect(prepare([prefix, block], text.replace("sample.txt", "other.txt"))).rejects.toThrow("Incomplete prompt");
});

for (const owner of ["person", "agent"]) {
  for (const result of [200, 403, 404, 429, "cut", "body cut"] as const) {
    test(owner + " saved draft picture " + String(result), async () => {
      const session = "n-" + owner;
      const detail = { ...summary, session, drafts: 1, ...(owner === "agent" ? {
        parent: "n-parent", call: { id: "c-proof", purpose: "review", state: "unclear", notice: "queued" },
      } : {}) };
      let restored = false;
      const writes: string[] = [];
      const sent: unknown[] = [];
      const m = new Matrix(new Service(async (path, init) => {
        if (path.startsWith("/v1/uploads/")) {
          const status = restored ? 200 : result;
          if (status === "cut") throw new TypeError("disconnected");
          if (status === "body cut") return new Response(new ReadableStream({
            start(controller) { controller.error(new Error("cut")); },
          }));
          return new Response(status === 200 ? file.bytes : null, { status, headers: { "content-type": file.media } });
        }
        if (path === "/v1/transcript") return Response.json({ first: 0, last: 0, events: [] });
        switch (requestTag(init.body)) {
          case "list": return Response.json({ tag: "listing", sessions: [detail] });
          case "history": return Response.json({ tag: "record", summary: detail, items: [] });
          case "drafts": return Response.json({ tag: "drafts", session, items: [
            { id: "d", revision: 1, text: "look", content: [file.part] },
            { id: "other", revision: 2, text: "untouched" },
          ] });
          default: writes.push(String(init.body)); throw new Error("unexpected write");
        }
      }));
      await m.connect((event) => sent.push(event), { link_v2: table, uploads: true, drafts: true });
      const page = JSON.stringify(await m.bootstrap(session));
      expect(page).toContain('"text":"look"');
      expect(page).toContain('"text":"untouched"');
      expect(page.includes("AQID")).toBe(result === 200);
      await m.changed(session);
      if (result !== 200) {
        await m.receive({ type: "edit_draft", session_id: session, id: "d", cmid: "edit", text: "new", content: [] });
        expect(writes).toEqual([]);
        expect(sent).toContainEqual(expect.objectContaining({ cmid: "edit", outcome: "rejected" }));
        restored = true;
        expect(JSON.stringify(await m.bootstrap(session))).toContain("AQID");
      }
    });
  }
}

for (const failures of [1, 3]) test("408 repeats only the PUT, bounded at three attempts: " + String(failures), async () => {
  let puts = 0;
  const service = new Service(async (_, init) => {
    expect(init.method).toBe("PUT");
    expect(init.body).toEqual(file.bytes);
    if (++puts <= failures) return new Response(null, { status: 408 });
    return Response.json({digest:file.part.digest, bytes:3, media:file.media});
  });
  service.configure({link_v2:table});
  expect(await service.upload("n-a", file)).toBe(failures === 1);
  expect(puts).toBe(Math.min(3, failures + 1));
});

// Native timeout signals use the real clock. Drive them and the simulated
// line from the same clock, including while a fetch body is being consumed.
async function onWeakLine(run: () => Promise<void>) {
  const timeout = AbortSignal.timeout;
  jest.useFakeTimers();
  AbortSignal.timeout = (ms) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(), ms);
    return controller.signal;
  };
  try {
    const done = run().then(() => undefined, (error: unknown) => error);
    await jest.advanceTimersByTimeAsync(600_000);
    const error = await done;
    if (error !== undefined) throw error;
  } finally {
    AbortSignal.timeout = timeout;
    jest.useRealTimers();
  }
}

const size = 8 * 1024 * 1024;
const fullPicture = (await prepare([{type:"image",mimeType:"image/png",data:Buffer.alloc(size,42).toString("base64")}],""))[0];
if (!fullPicture) throw new Error("no picture");

test("8 MiB PUT at 50 KB/s needs one attempt", () => onWeakLine(async () => {
  let attempts = 0;
  const service = new Service(async (_, init) => {
    attempts++;
    expect(init.body).toBe(fullPicture.bytes);
    for (let sent = 0; sent < size; sent += 50_000) {
      await new Promise((resolve) => setTimeout(resolve, 1000));
      init.signal?.throwIfAborted();
    }
    return Response.json({ digest:fullPicture.part.digest, media:fullPicture.media, bytes:size });
  });
  service.configure({link_v2:table});
  expect(await service.upload("n-a",fullPicture)).toBe(true);
  expect(attempts).toBe(1);
}));

for (const kind of ["picture","history","transcript"]) test("one 8 MiB " + kind + " download at 50 KB/s", () => onWeakLine(async () => {
  const json = kind === "history"
    ? { tag: "record", summary, items: Array.from({length:32}, (_, i) => ({
        prompt: "p-" + String(i), text: "a".repeat(262000), state: {tag: "kept", reason: "stopped"},
      })) }
    : { first:1, last:1, events:[{position:1,frame:"b".repeat(size - 100)}] };
  const data = kind === "picture" ? fullPicture.bytes : new TextEncoder().encode(JSON.stringify(json).padEnd(size));
  let calls = 0;
  const service = new Service(async (_, init) => {
    calls++;
    let sent = 0;
    const stream = new ReadableStream<Uint8Array>({
      async pull(controller) {
        await new Promise((resolve) => setTimeout(resolve,1000));
        init.signal?.throwIfAborted();
        controller.enqueue(data.subarray(sent,sent+50_000));
        sent += 50_000;
        if (sent >= data.length) controller.close();
      },
    });
    return new Response(stream, {headers:{"content-type":fullPicture.media, ...(kind === "history" ? {} : {"content-length":String(size)})}});
  });
  service.configure({link_v2:table});
  if (kind === "picture") expect((await service.attachment("n-a",fullPicture.part))["type"]).toBe("image");
  else if (kind === "history") {
    const answer = await service.command({tag:"history",session:"n-a"});
    expect(answer.tag === "ok" && answer.response.tag === "record" && answer.response.items.length).toBe(32);
  } else expect((await service.transcript("n-a",{})).events[0]?.frame.length).toBe(size - 100);
  expect(calls).toBe(1);
}));

test("an opening that outlasts the page's 30 second request reaches the same live line", () => onWeakLine(async () => {
  const messages: unknown[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({first:0,last:0,events:[]});
    if (requestTag(init.body) === "list") return Response.json({tag:"listing", sessions:[summary]});
    let chunks = 0;
    return new Response(new ReadableStream<Uint8Array>({
      async pull(controller) {
        await new Promise((resolve) => setTimeout(resolve, 5000));
        init.signal?.throwIfAborted();
        controller.enqueue(new Uint8Array(250_000).fill(32));
        if (++chunks === 8) {
          controller.enqueue(new TextEncoder().encode(JSON.stringify({tag:"record",summary,items:[]})));
          controller.close();
        }
      },
    }));
  }));
  await line.connect((msg) => messages.push(msg), {link_v2:table});
  const signal = AbortSignal.timeout(30_000);
  await line.bootstrap("n-a",signal);
  expect(signal.aborted).toBe(true);
  expect(messages).toContainEqual(expect.objectContaining({type:"ping"}));
  expect(messages).toContainEqual(expect.objectContaining({type:"snapshot",session_id:"n-a"}));
  expect(messages).toContainEqual(expect.objectContaining({type:"sync_patch",state:"queue:n-a"}));
  messages.length = 0;
  await line.bootstrap("n-a",AbortSignal.timeout(1000));
  expect(messages).not.toContainEqual(expect.objectContaining({type:"snapshot"}));
  const pending = line.bootstrap("n-a",AbortSignal.timeout(30_000));
  setTimeout(() => line.close(), 31_000);
  await pending;
  expect(messages).not.toContainEqual(expect.objectContaining({type:"snapshot"}));
}));

for (const [delay, chunkSize] of [[16_000, 50_000], [5000, 1000]] as const)
  test("a download cannot outwait its pause or byte budget " + String(delay), () => onWeakLine(async () => {
    const service = new Service(async (_, init) => {
      let chunks = 0;
      return new Response(new ReadableStream<Uint8Array>({
        async pull(controller) {
          await new Promise((resolve) => setTimeout(resolve, delay));
          init.signal?.throwIfAborted();
          controller.enqueue(new Uint8Array(chunkSize).fill(32));
          if (++chunks === 8) {
            controller.enqueue(new TextEncoder().encode('{"first":0,"last":0,"events":[]}'));
            controller.close();
          }
        },
      }));
    });
    service.configure({link_v2:table});
    await expect(service.transcript("n-a",{})).rejects.toThrow();
  }));

test("concurrent draft and detail reads transfer one picture and check access twice", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (!file) throw new Error("missing image");
  const checks: (string | null)[] = [];
  const service = new Service(async (_, init) => {
    const etag = new Headers(init.headers).get("if-none-match");
    checks.push(etag);
    return new Response(etag ? null : file.bytes, {
      status: etag ? 304 : 200, headers: { "content-type": file.media },
    });
  });
  service.configure({ link_v2: table });
  const read = () => service.attachment("n-a", file.part);
  const images = await Promise.all([read(), read()]);
  expect(images[0]).toEqual(images[1]);
  expect(checks).toEqual([null, '"' + file.part.digest + '"']);
});

for (const link of [false, true]) {
  for (const outcome of ["busy", "refused", "cut", "closed", "switched"]) {
    test("offline outbox preserves session order with link " + link + " and " + outcome, async () => {
      const marks = new Map<string, string>();
      const receipts = {
        getItem: (key: string) => marks.get(key) ?? null,
        setItem: (key: string, value: string) => { marks.set(key, value); },
      };
      const started = Promise.withResolvers<void>();
      const resume = Promise.withResolvers<void>();
      const attempts: string[] = [];
      const accepted: string[] = [];
      const messages: unknown[] = [];
      const service = new Service(async (_, init) => {
        if (typeof init.body !== "string") throw new Error("Missing command");
        const { tag, operation, session } = JSON.parse(init.body) as Record<string, string>;
        if (tag === "list") return Response.json({ tag: "listing", sessions: [summary, { ...summary, session: "n-b" }] });
        if (tag === "history") return Response.json({ tag: "record", summary: { ...summary, session }, items: [] });
        if (tag !== "prompt" || !operation) throw new Error("Unexpected command");
        attempts.push(operation);
        if (operation === "first" && attempts.length === 1) {
          started.resolve();
          await resume.promise;
          if (outcome === "cut") throw new Error("lost reply");
          const rule = outcome === "refused" ? "not accepted: session held"
            : "not accepted: session busy, retry with the same operation ID";
          return Response.json({ tag: "error", field: "session", value: session, rule }, { status: 409 });
        }
        accepted.push(operation);
        return Response.json({ tag: "accepted", session, operation });
      });
      const open = async () => {
        const line = new Matrix(service, receipts, 10000, 0);
        await line.connect((m) => messages.push(m), link ? { link_v2: table } : {});
        return line;
      };
      const send = (line: Matrix, cmid: string, session = "n-a") =>
        line.receive({ type: "submit", session_id: session, cmid, text: cmid });
      const line = await open();
      const pending = ["first", "second", "third", "first"].map((id) => send(line, id));
      await started.promise;
      await send(line, "other", "n-b");
      const before = [...attempts];
      if (outcome === "closed") line.close();
      if (outcome === "switched") line.canSubmit = id => id === "n-b";
      resume.resolve();
      await Promise.all(pending);
      line.close();
      expect(before).toEqual(["first", "other"]);
      if (outcome === "switched") expect(attempts).toEqual(before);
      if (outcome === "busy") {
        expect(attempts).toEqual(["first", "other", "first", "second", "third"]);
        expect(accepted).toEqual(["other", "first", "second", "third"]);
      } else {
        expect(accepted).toEqual(["other"]);
        if (outcome === "closed") return;
        for (const cmid of ["second", "third"]) {
          expect(messages).toContainEqual(expect.objectContaining({
            type: "command_result", session_id: "n-a", outcome: "rejected", cmid,
            message: expect.stringMatching(/waiting.*earlier/i),
          }));
        }
        if (outcome === "refused") {
          const retry = await open();
          await send(retry, "first");
          retry.close();
          expect(accepted).toEqual(["other", "first"]);
        }
      }
    });
  }
}

test("an accepted prompt lets the next write proceed even if the history refresh is cut", async () => {
  const writes: string[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    if (typeof init.body !== "string") throw new Error("Missing command");
    const { tag, operation } = JSON.parse(init.body) as Record<string, string>;
    if (tag === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (tag !== "prompt" || !operation) throw new Error("cut");
    writes.push(operation);
    return Response.json({ tag: "accepted", session: "n-a", operation });
  }));
  await line.connect(() => {});
  await Promise.all(["first", "second"].map(cmid =>
    line.receive({ type: "submit", session_id: "n-a", cmid, text: cmid })));
  expect(writes).toEqual(["first", "second"]);
});

for (const link of [false, true]) {
  test("a cut lookup cannot reject another posted prompt or unblock a fresh write, link " + link, async () => {
    const marks = new Map<string, string>();
    const calls: string[] = [];
    const rejected: unknown[] = [];
    const stored = ["first", "second"].map(prompt => ({
      prompt, text: prompt, state: { tag: "waiting", reason: { tag: "queued" } },
    }));
    let cut = true;
    const open = async () => {
      const line = new Matrix(new Service(async (_, init) => {
        const { tag, operation } = JSON.parse(String(init.body)) as Record<string, string>;
        if (tag === "list") return Response.json({ tag: "listing", sessions: [summary] });
        if (tag === "history") {
          if (cut) throw new Error("history unavailable");
          return Response.json({ tag: "record", summary, items: stored });
        }
        calls.push(tag + " " + operation);
        if (tag === "prompt") return Response.json({ tag: "accepted", session: "n-a", operation });
        if (cut && operation === "first") throw new Error("lookup cut");
        return Response.json({ tag: "lookup_result", operation, record: { tag: "record", summary, items: stored } });
      }), {
        getItem: key => marks.get(key) ?? null,
        setItem: (key, value) => { marks.set(key, value); },
      });
      await line.connect(m => {
        if (m["type"] === "command_result") rejected.push(m["cmid"]);
      }, link ? { link_v2: table } : {});
      return line;
    };
    const replay = async (...ids: string[]) => {
      const line = await open();
      await Promise.all(ids.map(cmid => line.receive({ type: "submit", session_id: "n-a", cmid, text: cmid })));
      line.close();
    };
    await replay("first", "second");
    await replay("first", "second", "fresh");
    expect(rejected).toEqual(["fresh"]);
    cut = false;
    await replay("first", "second");
    expect(calls).toEqual(["prompt first", "prompt second", "lookup first", "lookup second", "lookup first", "lookup second"]);
    expect(rejected).toEqual(["fresh"]);
  });
}

test("a joined notice already knows the last order when the reader starts", async () => {
  const service = new Service(async () => new Response(
    '{"session":"n-a","order":1099}\n{"session":"n-a","order":1200}\n{"beat":true}\n{"session":"n-a","order":1300}\n',
  ));
  service.configure({link_v2: table});
  const seen = [];
  for await (const key of service.watch(new AbortController().signal))
    seen.push([key, service.noticed.get("n-a")]);
  expect(seen).toEqual([["n-a",1200],["beat",1200],["n-a",1300]]);
});

test("a weak opening reads the visible tail once, then follows from its end", async () => {
  const session = "n-long";
  const summary = { session, title: session, created_ms: 1, changed_ms: 2, activity: "idle", approvals: 0,
    questions: 0, queued: 0, last: 900, provider: "codex", start: {tag:"ready"} };
  let reads = 0;
  let bytes = 0;
  let histories = 0;
  let followed = 0;
  const service = new Service(async (path, init) => {
    const body: unknown = JSON.parse(String(init.body));
    if (!record(body)) throw new Error("Invalid body");
    if (body["tag"] === "list") return Response.json({tag:"listing", sessions:[summary]});
    if (body["tag"] === "history") {
      histories++;
      return Response.json({tag:"record", summary, items:[]});
    }
    if (path.endsWith("/follow")) {
      followed = Number(body["after"]);
      return new Response(new ReadableStream());
    }
    reads++;
    const end = Number(body["before"] ?? 901);
    const length = Math.min(Number(body["limit"]), end - 1);
    const events = Array.from({length}, (_, i) => {
      const position = end - length + i;
      return {position, frame:JSON.stringify({type:"runtime",frame:{type:"worker_event",session_id:session,
        runtime_seq:position,worker_epoch:"one",event:{event:"update",update:{sessionUpdate:"agent_message_chunk",
          content:{type:"text",text:"word "}}}}})};
    });
    const data = JSON.stringify({first:1,last:900,events});
    bytes += new TextEncoder().encode(data).length;
    return new Response(data);
  });
  const line = new Matrix(service);
  await line.connect(() => undefined, {link_v2:{...table,max:0}});
  line.grows = true;
  line.looking = () => session;
  line.earlyConversation(session);
  await line.bootstrap(session);
  await new Promise(resolve => setImmediate(resolve));
  expect([reads,histories,followed]).toEqual([1,1,900]);
  expect(bytes).toBeLessThan(12000);
  line.close();
});

test("list probes share one read and use the current orders on an unchanged page", async () => {
  let requests = 0;
  let bytes = 0;
  const data = JSON.stringify({tag:"listing",sessions:[{ session:"n-a", title:"a", created_ms:1,
    changed_ms:2,activity:"idle", approvals:0, questions:0,queued:0,last:1,provider:"codex",start:{tag:"ready"}, order:4 }]});
  const version = "a".repeat(64);
  const service = new Service(async (_,init) => {
    requests++;
    if (new Headers(init.headers).get("matrix-known") === version)
      return new Response(null,{status:204, headers:{"matrix-orders":"7/99","matrix-version":version}});
    bytes += data.length;
    return new Response(data,{headers:{"matrix-version":version}});
  });
  const read = () => service.command({tag:"list"});
  await Promise.all([read(),read()]);
  const next = await read();
  expect([requests,bytes]).toEqual([2,data.length]);
  expect(next).toMatchObject({response:{sessions:[{order:7,changed_ms:99}]}});
});

test("a reconnect validates each list page, and a progressing 237 KB list survives forty seconds", () => onWeakLine(async () => {
  const lists: import("./service.ts").Listings = new Map();
  const version = "b".repeat(64);
  const page = {tag:"listing", sessions:Array.from({length:59}, (_,i) => ({
    ...summary, session:"n-"+String(i), order:i+1, options:[{id:"model", description:"a".repeat(3750)}],
  }))};
  const data = new TextEncoder().encode(JSON.stringify(page).padEnd(237495));
  let requests = 0;
  let bytes = 0;
  const connect = () => new Service(async (_,init) => {
    requests++;
    if (new Headers(init.headers).get("matrix-known") === version)
      return new Response(null,{status:204,headers:{"matrix-version":version,
        "matrix-orders":page.sessions.map((_,i)=>String(i+100)+"/99").join(",")}});
    let offset = 0;
    return new Response(new ReadableStream<Uint8Array>({
      async pull(controller) {
        await new Promise(resolve => setTimeout(resolve,5000));
        init.signal?.throwIfAborted();
        const chunk = data.slice(offset,offset+30000);
        bytes += chunk.length;
        offset += chunk.length;
        controller.enqueue(chunk);
        if (offset === data.length) controller.close();
      },
    }),{headers:{"matrix-version":version}});
  },undefined,undefined,lists);
  const first = connect();
  first.earlyList(0);
  const initial = await first.command({tag:"list"});
  expect(initial.tag).toBe("ok");
  first.forget();
  const again = await connect().command({tag:"list"});
  expect(Number(again.tag === "ok" && again.response.tag === "listing" && again.response.sessions.at(-1)?.order)).toBe(158);
  expect([requests,bytes]).toEqual([2,237495]);
}));

test("one list update per adjacent run in a watch packet, never across another read", async () => {
  const service = new Service(async () => new Response(new ReadableStream({
    start(controller) {
      const packet = (s:string) => controller.enqueue(new TextEncoder().encode(s));
      packet('{"beat":true}\n{}\n{}\n{"library":true}\n{}\n{"session":"n-a"}\n{}\n{}\n');
      packet('{}\n{}\n{"beat":true}\n{}\n');
      controller.close();
    },
  })));
  expect(await Array.fromAsync(service.watch(new AbortController().signal))).toEqual([
    "beat", null, "library", null, "n-a", null, null, "beat", null,
  ]);
});

test("an empty confirmation still checks every order and the next cursor", async () => {
  const version = "a".repeat(64);
  let order = "9/10";
  const service = new Service(async (_, init) => {
    if (new Headers(init.headers).has("matrix-known"))
      return new Response(null, {status:204,headers:{"matrix-version":version,"matrix-orders":order}});
    return Response.json({tag:"listing",sessions:[{...summary,order:1}],next:{position:7}},
      {headers:{"matrix-version":version}});
  });
  const ask = () => service.command({tag:"list"});
  expect((await ask()).tag).toBe("ok");
  service.earlyList(0);
  expect(await ask()).toMatchObject({response:{sessions:[{order:9,changed_ms:10}],next:{position:7}}});
  for (order of ["1/2,3/4", "9007199254740992/1", "1/no"]) expect((await ask()).tag).toBe("unknown");
  order = "100/102";
  expect(await ask()).toMatchObject({response:{sessions:[{order:100,changed_ms:102}]}});
});

test("a list change after the watch greeting must refresh a prefetched list", async () => {
  const service = new Service(async () => new Response("{}\n{}\n{}\n"));
  expect(await Array.fromAsync(service.watch(new AbortController().signal))).toEqual([null, null]);
});

test("choices are per list reply, literal on old services and never chained", async () => {
  const row = (id: string, extra: object) => ({ session:"n-"+id, title:id, created_ms:1, changed_ms:2,
    activity:"idle", approvals:0, questions:0,queued:0,last:1,provider:"codex",start:{tag:"ready"}, ...extra });
  const options = [{id:"model",name:"Model"}];
  const read = (second: object, third: object) => new Service(async (_,init) => {
    expect(new Headers(init.headers).get("matrix-reads")).toContain("choices_once");
    return Response.json({tag:"listing",sessions:[row("a",{options}),row("b",second),row("c",third)]});
  }).command({tag:"list"});
  const literal = await read({options},{});
  expect(literal).toMatchObject({response:{tag:"listing"}});
  expect(await read({options_ref:0},{})).toEqual(literal);
  for (const bad of [{options_ref:1},{options_ref:2},{options_ref:-1},{options_ref:0,options}])
    expect(await read({options_ref:0},bad)).toMatchObject({tag:"unknown"});
});

test("a reload that shows text before the list transfers its tail once and rechecks access", async () => {
  for (const change of ["none", "advance", "listed", "refuse", "mutable", "new line"]) {
    const session = "n-reload";
    let last = 50;
    let reads = 0;
    let refused = false;
    const service = new Service(async (path, init) => {
      const body: unknown = JSON.parse(String(init.body));
      if (!record(body)) throw new Error("body");
      const summary = { session, title: "reload", created_ms: 1, changed_ms: 2, activity: "busy",
        approvals: 0, questions: 0, queued: 0, last, provider: "codex", start: { tag: "ready" } };
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
      if (refused) return new Response(null, { status: 403 });
      if (body["tag"] === "history") return Response.json({ tag: "record", summary, items: [] });
      if (path !== "/v1/transcript") throw new Error(path);
      reads++;
      const events = Array.from({ length: 32 }, (_, i) => {
        const position = last - 31 + i;
        const update = change === "mutable" && i === 1
          ? { sessionUpdate: "tool_call", toolCallId: "t", title: "tool" }
          : { sessionUpdate: "agent_message_chunk", content: { type: "text", text: String(position) } };
        return { position, frame: JSON.stringify({ type: "runtime", frame: { type: "worker_event",
          session_id: session, runtime_seq: position, worker_epoch: "one", event: { event: "update", update } } }) };
      });
      return Response.json({ first: 1, last, events });
    });
    const line = new Matrix(service);
    const offers = { link_v2: { ...table, max: 0 } };
    const ready = Promise.withResolvers<void>();
    const listed = Promise.withResolvers<void>();
    line.readable = ready.resolve;
    const connecting = line.connect(() => undefined, offers, [], undefined, listed.promise);
    await ready.promise;
    const read = () => line.bootstrap(session, undefined, undefined, true);
    const early = await read();
    if (change === "listed") last++;
    listed.resolve();
    await connecting;
    if (change === "advance") last++;
    if (change === "refuse") refused = true;
    if (change === "new line") {
      line.close();
      await line.connect(() => undefined, offers);
    }
    line.select(session);
    if (refused) await expect(read()).rejects.toThrow();
    else {
      const first = (body: unknown) => record(body) && Array.isArray(body["messages"]) ? body["messages"][0] : undefined;
      const result = first(await read());
      expect(result).toBeDefined();
      if (change === "advance" || change === "listed") expect(JSON.stringify(result)).toContain('"seq":51');
      else expect(result).toEqual(first(early));
      expect(reads).toBe(change === "none" ? 1 : 2);
      await read();
      expect(reads).toBe(change === "none" ? 2 : 3);
    }
    line.close();
  }
});

test("an old single-frame image above eight MiB survives the upload boundary", async () => {
  const image = (bytes: number) => ({type:"image", mimeType:"image/png", data:Buffer.alloc(bytes, 42).toString("base64")});
  const large = image(9 * 1024 * 1024 + 1);
  const frame = JSON.stringify({type:"prompt",session_id:"n-a",text:"x",content:[large]});
  expect(Buffer.byteLength(frame)).toBeLessThan(16 * 1024 * 1024);
  const [file] = await prepare([large],"x");
  expect(file?.bytes.byteLength).toBe(9 * 1024 * 1024 + 1);
  const repeated = image(6 * 1024 * 1024);
  await expect(prepare([repeated,repeated],"x")).rejects.toThrow();
});

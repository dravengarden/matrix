import { asking } from "./wireFixtures.ts";
import { textBody } from "./fixture/inspect.ts";
import { createHash } from "node:crypto";
import { expect, jest } from "bun:test";
import { test } from "./fixture/time.ts";
import forms from "./fixture/forms.json";
import { Matrix, questionKey } from "./line.ts";
import { Service } from "./service.ts";
import { shown, type Json } from "./wire.ts";

import { session, summary, listing, history, object, parse, stored, frame, update, page, client } from "./wireFixtures.ts";
test("every recorded form and approval reaches the service as the person answered it", async () => {
  for (const { name, request, content } of forms) {
    const options = request.options.map((option) => option.optionId);
    const answers =
      content === undefined ? options : ["accept:" + JSON.stringify(content), "decline"];
    for (const given of answers) {
      const { sent, errors, choose } = await asking(request.request_id, options);
      await choose(given);
      expect([name, errors()]).toEqual([name, []]);
      expect(sent).toHaveLength(1);
      expect([name, sent[0]?.["option"], sent[0]?.["answer"]]).toEqual(
        given.startsWith("accept:")
          ? [name, "accept", JSON.stringify(content)]
          : [name, given, undefined],
      );
    }
  }
});
test("an answer finds its question when the worker's ID is no token", async () => {
  // The digests are those of `question_key` in the service.
  const quoted = '"ask-1"';
  const key = await questionKey(quoted);
  expect(key).toBe("acp-" + createHash("sha256").update(quoted).digest("hex"));
  expect(await questionKey("ask-1")).toBe("ask-1");
  expect(await questionKey(key)).not.toBe(key);
  const { sent, errors, choose } = await asking(quoted, ["once", "reject"], key);
  await choose("once");
  expect(errors()).toEqual([]);
  expect([sent[0]?.["request"], sent[0]?.["option"]]).toEqual([key, "once"]);
});
test("an answer fits in full or is refused before anything is sent", async () => {
  const of = (length: number) => "accept:" + JSON.stringify({ a: "\u754c".repeat(length - 8) });
  const fits = await asking("q", ["accept", "decline"]);
  await fits.choose(of(8192));
  expect(fits.sent).toHaveLength(1);
  const long = await asking("q", ["accept", "decline"]);
  await long.choose(of(8193));
  expect(long.sent).toEqual([]);
  expect(long.errors()).toEqual(["This answer is too long. Nothing was sent."]);
  const choice = await asking("q", ["allow_once", "decline"]);
  await choice.choose('accept:{"a":"b"}');
  expect(choice.sent).toEqual([]);
  expect(choice.errors()).toHaveLength(1);
});
test("summary context, attention and start holds are projected with one call for two hundred rows", async () => {
  const out: Json[] = [];
  const rows = Array.from({ length: 200 }, (_, i) => ({
    ...summary,
    session: "n-" + String(i),
    context: { used: 1, size: 5, observed_at_ms: 16 },
    approvals: 1,
    questions: 2,
    start: { tag: "held", reason: "please check" },
  }));
  let count = 0;
  await client(() => {
    count++;
    return { tag: "listing", sessions: rows };
  }).connect((m) => out.push(m));
  expect(count).toBe(1);
  const sessions = out[0]?.["sessions"];
  expect(sessions).toHaveLength(200);
  expect(Array.isArray(sessions) ? sessions[199] : null).toMatchObject({
    id: "n-199",
    attention: { approvals: 1, questions: 2 },
    resource_wait: "please check",
    context_used: 1,
    usage: { used: 1, size: 5, observed_at_ms: 16 },
    context_size: 5,
    created_at_ms: 1,
  });
});

test("only a linked echo can appear as a composer prompt, worker updates cannot supply controller cards", () => {
  const value = {
    sessionUpdate: "user_message_chunk",
    content: { type: "text", text: "echo" },
    promptOrigin: { actor: "human", source: "composer" },
    _cowboy: { doc_card: "not a committed pin", other: true },
  };
  const result = shown(session, frame(1, { event: "update", update: value, cmid: "raw" }));
  expect(result).toEqual({
    tag: "envelope",
    envelope: {
      session_id: session,
      seq: 1,
      kind: "update",
      update: {
        ...value,
        _cowboy: { other: true },
        promptOrigin: { actor: "cowboy", source: "unverified_worker" },
        autoResumed: true,
      },
    },
  });
});

test("live projection remembers a phase and one resolution until the next request", async () => {
  const request = { event: "permission_request", request_id: "q", tool_call: {}, options: [] };
  const answer = { event: "permission_resolved", request_id: "q", option_id: "yes" };
  const busy = { event: "status", state: "busy" };
  const messages: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    if (body["after"] === undefined)
      return page([frame(1, busy), frame(2, request), frame(3, answer)]);
    return page(
      [busy, answer, request, answer, { event: "turn_ended", stop_reason: "EndTurn" }, busy].map(
        (e, i) => frame(i + 4, e),
      ),
      9,
    );
  });
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  await line.changed(session);
  expect(
    messages.filter((m) => m["type"] === "event").map((m) => object(m["envelope"])["seq"]),
  ).toEqual([6, 7, 8, 9]);
});

test("a page starting with repeated busy does not reintroduce the phase", async () => {
  const line = client((body) => {
    if (body["tag"] === "history") return history;
    if (body["before"] === 2) return page([frame(1, { event: "turn_started", turn_id: "one" })], 3);
    return page([frame(2, { event: "status", state: "busy" }), frame(3, update)], 3);
  });
  const previous = await line.older(session, 4);
  expect(previous["events"]).toEqual([
    { kind: "update", seq: 3, session_id: session, update: update.update },
  ]);
  const messages = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(messages)) throw new Error("missing snapshot");
  expect(object(messages[0])["events"]).toEqual(previous["events"]);
});

test("only the displayed conversation accepts a new submission, a receipt stays with its original session", async () => {
  const calls: unknown[] = [];
  const sent: Json[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    const request = parse(init.body);
    if (request["tag"] === "list") return Response.json(listing);
    calls.push([request["tag"], request["session"]]);
    return new Response(null, { status: 502 });
  }));
  await line.connect(message => sent.push(message));
  let displayed = "n-other";
  line.canSubmit = id => id === displayed;
  const input = { type: "submit", session_id: session, cmid: "first", text: "draft" };
  await line.receive(input);
  expect(calls).toEqual([]);
  expect(sent.at(-1)?.["outcome"]).toBe("rejected");
  // A review operation can wait for its fork. If the page never selects
  // that fork, even the completed wait must leave the prompt unsent.
  const waits: string[][] = [];
  line.waitForSelection = (id, operation) => {
    waits.push([id, operation]);
    return Promise.resolve();
  };
  await line.receive({ ...input, cmid: "review-unselected" });
  expect(waits).toEqual([[session, "review-unselected"]]);
  expect(calls).toEqual([]);
  expect(sent.at(-1)?.["outcome"]).toBe("rejected");
  const paint = Promise.withResolvers<void>();
  const restoring = Promise.withResolvers<void>();
  line.waitForSelection = () => {
    restoring.resolve();
    return paint.promise;
  };
  const pending = line.receive({ ...input, cmid: "second" });
  await Promise.race([restoring.promise, pending]);
  expect(calls).toEqual([]);
  displayed = session;
  paint.resolve();
  await pending;
  displayed = "n-other";
  await line.receive({ ...input, cmid: "second" });
  expect(calls).toEqual([["prompt", session], ["lookup", session]]);
});

test("a prompt 401 releases only its own mark, a lookup 401 cannot permit replay", async () => {
  const calls: unknown[] = [];
  const sent: Json[] = [];
  const marks = new Map<string, string>();
  const line = new Matrix(
    new Service(async (_, init) => {
      const req = parse(init.body);
      if (req["tag"] === "list") return Response.json(listing);
      calls.push(req["tag"]);
      return new Response(null, { status: calls.length === 2 ? 502 : 401 });
    }),
    {
      getItem: (k) => marks.get(k) ?? null,
      setItem: (k, v) => {
        marks.set(k, v);
      },
    },
  );
  await line.connect((m) => sent.push(m));
  const submit = { type: "submit", session_id: session, cmid: "first", text: "hello" };
  for (let i = 0; i < 4; i++) await line.receive(submit);
  expect(calls).toEqual(["prompt", "prompt", "lookup", "lookup"]);
  expect(sent).toContainEqual({
    type: "command_result",
    session_id: session,
    cmid: "first",
    outcome: "rejected",
    message: "Sign in again. Your prompt was not sent.",
  });
});
test("kept text carries the service reason in its draft and session", async () => {
  const items = [
    { prompt: "op", text: "full text", state: { tag: "kept", reason: "Start refused" } },
  ];
  const line = client((body) =>
    body["tag"] === "list" ? listing : body["tag"] === "history" ? { ...history, items } : page([]),
  );
  await line.connect(() => undefined);
  const value = JSON.stringify(await line.bootstrap(session));
  expect(value).toContain('"kept_reason":"Start refused"');
  expect(value).toContain("full text");
});
test("lost 5 MiB PUT reply repeats only the upload, a lost prompt reply permits lookup only", async () => {
  const data = new Uint8Array(5 * 1024 * 1024);
  const digest = Buffer.from(await crypto.subtle.digest("SHA-256", data)).toString("hex");
  const content = [
    { type: "image", data: Buffer.from(data).toString("base64"), mimeType: "image/png" },
  ];
  const calls: string[] = [];
  const commands: Json[] = [];
  const saved = new Map<string, string>();
  const page = async () => {
    const line = new Matrix(
      new Service(async (path, init) => {
        if (init.method === "PUT") {
          calls.push(path);
          if (calls.length === 1) throw new Error("lost receipt");
          return Response.json({ digest, bytes: data.length, media: "image/png" });
        }
        const body = parse(init.body);
        if (body["tag"] === "list") return Response.json(listing);
        commands.push(body);
        throw new Error("lost answer");
      }),
      {
        getItem: (key) => saved.get(key) ?? null,
        setItem: (key, value) => {
          saved.set(key, value);
        },
      },
    );
    await line.connect(() => {}, { uploads: true });
    return line;
  };
  const msg = { type: "submit", session_id: session, cmid: "image", text: "look", content };
  await (await page()).receive(msg);
  await (await page()).receive(msg);
  expect(calls).toEqual(["/v1/uploads/" + digest, "/v1/uploads/" + digest]);
  expect(commands).toEqual([
    {
      tag: "prompt",
      operation: "image",
      session,
      text: "look",
      content: [{ type: "image", name: "image", digest }],
    },
    { tag: "lookup", operation: "image", session },
  ]);
});
test("a missing or mismatched upload receipt sends no prompt", async () => {
  let writes = 0;
  const line = new Matrix(
    new Service(async (path, init) => {
      if (init.method === "PUT")
        return Response.json({ digest: "wrong", bytes: 1, media: "image/png" });
      if (parse(init.body)["tag"] === "list") return Response.json(listing);
      writes++;
      throw new Error(path);
    }),
  );
  await line.connect(() => {}, { uploads: true });
  await line.receive({
    type: "submit",
    session_id: session,
    cmid: "mixed",
    text: "keep",
    content: [{ type: "image", data: "YQ==", mimeType: "image/png" }],
  });
  expect(writes).toBe(0);
});

test("an outbox replay missing its image cannot overtake hashing or a lost PUT", async () => {
  const calls: unknown[] = [];
  const line = new Matrix(
    new Service(async (_path, init) => {
      if (init.method === "PUT") throw new Error("cut");
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json(listing);
      calls.push(textBody(body["tag"]));
      throw new Error("unexpected command");
    }),
  );
  await line.connect(() => {}, { uploads: true });
  const msg = { type: "submit", session_id: session, cmid: "same", text: "inspect" };
  const full = line.receive({
    ...msg,
    content: [{ type: "image", data: "YQ==", mimeType: "image/png" }],
  });
  await line.receive(msg);
  await full;
  await line.receive(msg);
  expect(calls).toEqual([]);
});

test("composer text blocks accompany inline images and files but never replace missing bytes", async () => {
  const commands: Json[] = [];
  const line = new Matrix(
    new Service(async (path, init) => {
      if (init.method === "PUT")
        return Response.json({
          digest: path.split("/").at(-1),
          bytes: 1,
          media: new Headers(init.headers).get("content-type"),
        });
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json(listing);
      commands.push(body);
      throw new Error("cut");
    }),
  );
  await line.connect(() => {}, { uploads: true });
  const text = "before![photo](matrix-att:one)after";
  const msg = { type: "submit", session_id: session, cmid: "mixed", text };
  await line.receive({
    ...msg,
    content: [
      { type: "text", text: "before" },
      { type: "image", mimeType: "image/png", data: "YQ==" },
      { type: "text", text: "after" },
      {
        type: "resource",
        resource: { uri: "attachment:///two%20words.txt", mimeType: "text/plain", text: "b" },
      },
    ],
  });
  await line.receive({ ...msg, cmid: "stripped", content: [] });
  expect(commands).toHaveLength(1);
  expect(commands[0]).toMatchObject({
    operation: "mixed",
    text,
    content: [
      { type: "image", name: "image" },
      { type: "file", name: "two words.txt" },
    ],
  });
});

test("only an accepted form carries the service's recorded answer", () => {
  const answer = JSON.stringify({ pick: "red" });
  for (const option of ["accept", "decline"]) {
    const row = frame(2, { event: "permission_resolved", request_id: "q", option_id: option });
    const result = shown(session, stored({ ...row, answer }));
    if (result.tag !== "envelope" || result.envelope.kind !== "permission_resolved")
      throw new Error("missing resolution");
    expect(result.envelope.answer).toBe(option === "accept" ? answer : undefined);
  }
});

test("a silent watch ends so a reconnect can read the complete list", async () => {
  const wait = globalThis.setTimeout;
  const service = new Service(async () => new Response(new ReadableStream<Uint8Array>({
    start(controller) { controller.enqueue(new TextEncoder().encode("{}\n")); },
  })));
  const stream = service.watch(new AbortController().signal);
  expect((await stream.next()).value).toBeNull();
  try {
    Object.assign(globalThis, { setTimeout: (run: () => void) => wait(run, 2) });
    expect((await stream.next()).done).toBe(true);
  } finally {
    Object.assign(globalThis, { setTimeout: wait });
  }
});

test("a watch whose beat is late ends when a question asked later is answered, and only then", async () => {
  jest.useFakeTimers();
  try {
    for (const answers of [true, false]) {
      const say = Promise.withResolvers<ReadableStreamDefaultController<Uint8Array>>();
      const service = new Service(async path => path === "/v1/watch"
        ? new Response(new ReadableStream<Uint8Array>({ start(controller) { say.resolve(controller); } }))
        : answers ? Response.json({}) : new Promise<Response>(() => undefined));
      const beat = new TextEncoder().encode('{"beat":true}\n');
      const stream = service.watch(new AbortController().signal);
      const first = stream.next();
      const controller = await say.promise;
      controller.enqueue(beat);
      expect((await first).value).toBe("beat");
      let next = stream.next();
      jest.advanceTimersByTime(11_000);
      controller.enqueue(beat);
      expect((await next).value).toBe("beat");
      next = stream.next();
      let ended = false;
      next.then(({ done }) => { ended = done === true; }, () => undefined);
      jest.advanceTimersByTime(12_000);
      for (let turn = 0; turn < 20; turn++) await Promise.resolve();
      expect(ended).toBe(answers);
      // A line without any answer keeps the time it had.
      jest.advanceTimersByTime(8000);
      expect((await next).done).toBe(true);
    }
  } finally {
    jest.useRealTimers();
  }
});

test("a prompt refused while the worker reports is asked again under its own ID, any other refusal is final", async () => {
  for (const [rule, times] of [
    ["not accepted: session busy, retry with the same operation ID", 11],
    ["not accepted: session held", 1],
  ] as const) {
    const asked: unknown[] = [];
    const sent: Json[] = [];
    const line = new Matrix(
      new Service(async (_, init) => {
        const req = parse(init.body);
        if (req["tag"] === "list") return Response.json(listing);
        asked.push(req["operation"]);
        return Response.json({ tag: "error", field: "session", rule, value: session }, { status: 409 });
      }),
      { getItem: () => null, setItem: () => undefined },
      10_000,
      0,
    );
    await line.connect((m) => sent.push(m));
    await line.receive({ type: "submit", session_id: session, cmid: "first", text: "hello" });
    expect(asked).toEqual(Array.from({ length: times }, () => "first"));
    expect(sent.filter((m) => m["type"] === "command_result")).toEqual([
      { type: "command_result", session_id: session, cmid: "first", outcome: "rejected", message: rule },
    ]);
  }
});

test("a partial window asks the page to reconcile only with child observation offered", async () => {
  for (const enabled of [false, true]) {
    const line = client((body) =>
      body["tag"] === "list" ? listing : body["tag"] === "history" ? history : page([], 0),
    );
    await line.connect(() => {}, { worker_subagents: enabled });
    const bootstrap = await line.bootstrap(session);
    expect(bootstrap?.["subagent_state"]).toEqual(enabled ? {
      session_id: session, epoch: session, incarnation: null, complete: false, watermark_seq: 0, items: [],
    } : undefined);
  }
});

test("a long conversation lets the reader trim its existing boundary read and pages back without a gap", async () => {
  const question = { ...update, update: { ...update.update, sessionUpdate: "user_message_chunk" } };
  const turn = [{ event: "turn_started" }, question, update, { event: "turn_ended", stop_reason: "EndTurn" }];
  let reads = 0;
  const line = client((body) => {
    if (body["tag"] === "history") return history;
    ++reads;
    const end = Number(body["before"] ?? 481) - 1;
    const length = Math.min(128, end);
    return page(Array.from({ length }, (_, i) => frame(end - length + 1 + i, turn[i % 4] ?? update)), 480);
  });
  const messages = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(messages)) throw new Error("missing snapshot");
  const events = object(messages[0])["events"];
  if (!Array.isArray(events)) throw new Error("missing events");
  expect(reads).toBe(2);
  expect(events).toHaveLength(252);
  expect(events[0]).toMatchObject({ seq: 229 });
  const previous = (await line.older(session, 229))["events"];
  if (!Array.isArray(previous)) throw new Error("missing older events");
  expect(previous.at(-1)).toMatchObject({ seq: 228 });
});

test("the bootstrap boundary read never extends the snapshot across a clear", async () => {
  const turn = [{ event: "turn_started" }, update, update, { event: "turn_ended", stop_reason: "EndTurn" }];
  const line = client((body) => {
    if (body["tag"] === "history") return history;
    const end = Number(body["before"] ?? 257) - 1;
    return page(Array.from({ length: 128 }, (_, i) => {
      const seq = end - 127 + i;
      return frame(seq, seq === 115 ? { event: "update", update: { sessionUpdate: "context_cleared" } }
        : turn[i % 4] ?? update);
    }), 256);
  });
  const messages = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(messages)) throw new Error("missing snapshot");
  const events = object(messages[0])["events"];
  if (!Array.isArray(events)) throw new Error("missing events");
  expect(events[0]).toMatchObject({ seq: 129 });
});

test("reopening mid-reply restores its leading chunks within a bounded snapshot", async () => {
  for (const count of [700, 3000]) {
    const frames = Array.from({ length: count }, (_, i) => frame(i + 1, {
      event: "update",
      update: { ...update.update, messageId: "same", content: {type: "text", text: String(i)} },
    }));
    let reads = 0;
    const line = client((body) => {
      if (body["tag"] === "history") return history;
      const end = Number(body["before"] ?? count + 1) - 1;
      reads++;
      return page(frames.slice(Math.max(0, end - 128), end), count);
    });
    const messages = (await line.bootstrap(session))?.["messages"];
    if (!Array.isArray(messages)) throw new Error("missing snapshot");
    const events = object(messages[0])["events"];
    if (!Array.isArray(events)) throw new Error("missing events");
    expect(events.map((event) => object(event)["seq"])).toEqual(
      frames.slice(-1024).map((event) => event.position),
    );
    expect(reads).toBeLessThanOrEqual(8);
    expect(object(messages[0])["reached_start"]).toBe(count <= 1024);
  }
});

test("HTTP 500 keeps a prompt unconfirmed until its first matching receipt, without replay", async () => {
  const calls: unknown[] = [];
  const messages: Json[] = [];
  const record = { ...history, items: [{prompt:"op", text:"body", state:{tag:"waiting", reason:{tag:"queued"}}}] };
  const line = new Matrix(new Service(async (_, init) => {
    const request = parse(init.body);
    if (request["tag"] === "list") return Response.json(listing);
    if (request["tag"] === "history") return Response.json(record);
    calls.push(request["tag"]);
    if (calls.length === 2) return Response.json({tag:"lookup_result", operation:"op", record});
    return Response.json({tag:"error", field:"operation", rule:"not accepted: unavailable", value:""}, {status:500});
  }), { getItem: () => null, setItem: () => undefined }, 1);
  await line.connect(m => messages.push(m));
  try {
    await line.receive({type:"submit",session_id:session,cmid:"op",text:"body"});
    expect(messages.some(m => String(m["message"]).includes("unconfirmed"))).toBe(true);
    for (let i = 0; i < 100 && !messages.some(m => JSON.stringify(m["confirmed"]) === '["op"]'); i++)
      await new Promise(resolve => setTimeout(resolve, 2));
    expect(calls).toEqual(["prompt", "lookup"]);
    expect(messages.some(m => JSON.stringify(m["confirmed"]) === '["op"]')).toBe(true);
    expect(messages.some(m => m["outcome"] === "rejected")).toBe(false);
  } finally {
    line.close();
  }
});

test("a refused lookup cannot prove the original write was refused", async () => {
  const service = new Service(async () => Response.json({
    tag:"error", field:"account", rule:"not accepted: account unavailable or ambiguous", value:"",
  }, {status:409}));
  expect((await service.command({tag:"lookup",session,operation:"op"})).tag).toBe("unknown");
});

test("Stop on an old idle page reads the current prompt without an offer", async () => {
  const stops: Json[] = [];
  let running = false;
  const line = client((q) => {
    switch (q["tag"]) {
      case "list": return listing;
      case "history": return running
        ? { ...history, summary: { ...summary, activity: "busy" }, items: [
          { prompt: "current", text: "work", state: { tag: "running" } },
        ] }
        : history;
      case "stop":
        stops.push(q);
        return {tag:"accepted", session, operation:q["operation"]};
      default: return page([], 0);
    }
  });
  await line.connect(() => {});
  await line.bootstrap(session);
  running = true;
  await line.receive({ type: "cancel", session_id: session });
  expect(stops).toHaveLength(1);
  expect(stops[0]).toMatchObject({ session, turn_only: true, prompt: "current" });
  line.close();
});

test("structured plan progress reaches both a live page and a reopened conversation", async () => {
  const entries = [
    { content: "Read fixture", priority: "medium", status: "completed" },
    { content: "Check result", priority: "medium", status: "in_progress" },
  ];
  const plan = { type: "items", planId: "codex-structured-plan", entries };
  const progress = frame(2, { event: "update", update: { sessionUpdate: "plan_update", plan } });
  const rows = [frame(1, { event: "turn_started" })];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    return page(rows.slice(Number(body["after"] ?? 0)), rows.length);
  });
  const messages: Json[] = [];
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  rows.push(progress);
  await line.changed(session);
  const expected = { kind: "update", session_id: session, seq: 2, update: { sessionUpdate: "plan", entries } };
  expect(messages.filter((m) => m["type"] === "event")).toMatchObject([{ envelope: expected }]);
  const snapshot = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(snapshot)) throw new Error("missing snapshot");
  expect(object(snapshot[0])["events"]).toMatchObject([{}, expected]);
  line.close();
});

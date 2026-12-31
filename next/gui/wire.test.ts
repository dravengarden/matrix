import { createHash } from "node:crypto";
import { expect, test } from "bun:test";
import { record, decodeEvent, Refusal } from "../crates/service/contract.generated.ts";
import forms from "./fixture/forms.json";
import { Matrix, questionKey } from "./line.ts";
import { SideQuestions } from "./side.ts";
import { Service } from "./service.ts";
import { shown, type Json } from "./wire.ts";

const session = "n-recorded";
const summary = {
  title: "recording",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  last: 0,
  session,
  provider: "codex",
  start: { tag: "ready" },
};
const listing = { tag: "listing", sessions: [summary] };
const history = { tag: "record", summary, items: [] };
const object = (value: unknown): Json => {
  if (!record(value)) throw new Error("expected object");
  return value;
};
const parse = (text: unknown): Json => {
  if (typeof text !== "string") throw new Error("expected JSON text");
  return object(JSON.parse(text));
};
function stored(raw: unknown) {
  const event = decodeEvent(raw);
  if (event instanceof Refusal) throw new Error(event.field);
  return event;
}
function frame(position: number, event: Json, id = session, epoch = "one") {
  return stored({
    position,
    frame: JSON.stringify({
      type: "runtime",
      frame: {
        type: "worker_event",
        session_id: id,
        runtime_seq: position,
        worker_epoch: epoch,
        event,
      },
    }),
  });
}
const update = {
  event: "update",
  update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "abc" } },
};
const page = (events: readonly unknown[], last = events.length) => ({
  events,
  first: last === 0 ? 0 : 1,
  last,
});
const client = (answer: (body: Json) => unknown): Matrix =>
  new Matrix(new Service(async (_, init) => Response.json(answer(parse(init.body)))));

// Reference: src/remote_runtime.rs apply_worker_status and event projection,
// src/core.rs set_status_if_revision, components/store/src/agent_model.rs Event.
// The session position replaces Hub sequence. Only the user echo has the public ID.
test("recorded turn matches the server projection including tool payloads and native usage", async () => {
  const rows = (await Bun.file(import.meta.dir + "/fixture/recorded.jsonl").text())
    .trim()
    .split("\n");
  const expected: Json[] = [];
  const frames = rows.map((frame, i) => ({
    position: i + 1,
    frame,
    ...(i === 5 ? { prompt: "op" } : {}),
  }));
  for (const [index, raw] of rows.entries()) {
    const seq = index + 1;
    const event = object(object(parse(raw)["frame"])["event"]);
    const base = { session_id: session, seq };
    const result = shown(
      session,
      stored({ position: seq, frame: raw, ...(seq === 6 ? { prompt: "op" } : {}) }),
    );

    if (seq === 5) continue; // Repeated busy after turn_started.
    if ([1, 2].includes(seq)) expect(result.tag).toBe("nothing");
    else if ([3, 4, 35].includes(seq))
      expected.push({
        ...base,
        kind: "lifecycle",
        status: seq === 4 ? "busy" : "running",
        detail: null,
      });
    else if ([11, 14, 17, 31].includes(seq))
      expect(result).toEqual({
        tag: "context",
        used: Number(event["used"]),
        size: Number(event["size"]),
        raw: event["raw"],
        at: Number(event["observed_at_ms"]),
      });
    else if (seq === 34)
      expected.push({ ...base, kind: "turn_end", stop_reason: "EndTurn", usage: event["usage"] });
    else
      expected.push({
        ...base,
        kind: "update",
        update:
          seq === 6
            ? { ...object(event["update"]), promptOrigin: { actor: "human", source: "composer" } }
            : event["update"],
        ...(seq === 6 ? { cmid: "op" } : {}),
      });
  }
  expect(rows).toHaveLength(35);
  const line = client((body) => (body["tag"] === "history" ? history : page(frames)));
  const messages = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(messages)) throw new Error("missing snapshot");
  expect(object(messages[0])["events"]).toEqual(expected);
  expect((await line.older(session, 36))["events"]).toEqual(expected);
});

test("worker errors are separate from envelopes, permission shapes survive and absent usage is omitted", () => {
  const project = (event: Json) => shown(session, frame(1, event));
  const base = { session_id: session, seq: 1 };
  const question = {
    request_id: "r",
    tool_call: { toolCallId: "a" },
    options: [{ optionId: "yes" }],
  };
  expect(project({ event: "permission_request", ...question })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "permission_request", ...question },
  });
  expect(project({ event: "permission_resolved", request_id: "r", option_id: null })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "permission_resolved", request_id: "r", option_id: "rejected (cancelled)" },
  });
  expect(project({ event: "turn_ended", stop_reason: "Cancelled", usage: null })).toStrictEqual({
    tag: "envelope",
    envelope: { ...base, kind: "turn_end", stop_reason: "Cancelled" },
  });
  for (const event of ["error", "command_rejected"])
    expect(project({ event, message: "failed" })).toEqual({ tag: "error", message: "failed" });
  expect(project({ event: "status", state: "draining" })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "lifecycle", status: "running", detail: null },
  });
  expect(shown(session, stored({ ...frame(1, update), prompt: "other" }))).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "update", update: update.update },
  });
});

test("foreign frames, wrong directions and duplicate positions cannot be relabelled", async () => {
  expect(() => shown(session, frame(1, update, "n-foreign"))).toThrow();
  expect(() =>
    shown(
      session,
      stored({ position: 1, frame: '{"type":"command","frame":{"event":{"event":"ready"}}}' }),
    ),
  ).toThrow();
  const service = new Service(async () =>
    Response.json(page([frame(1, update), frame(1, update)])),
  );
  await expect(service.transcript(session, {})).rejects.toThrow();
});
test("all list pages without per-session reads, never publish a partial list", async () => {
  for (const fail of [false, true]) {
    const calls: unknown[] = [];
    const line = client((body) => {
      calls.push(body["tag"]);
      if (body["tag"] !== "list") return history;
      if (body["after"] === undefined) return { ...listing, next: { position: 1 } };
      if (fail) throw new Error("offline");
      return { ...listing, sessions: [{ ...summary, session: "n-b" }] };
    });
    const messages: Json[] = [];
    const connected = line.connect((m) => messages.push(m));
    if (fail) {
      await expect(connected).rejects.toThrow();
      expect(messages).toEqual([]);
    } else {
      await connected;
      expect(messages[0]?.["sessions"]).toHaveLength(2);
    }
    expect(calls).toEqual(["list", "list"]);
  }
});
test("POST watch decodes split notices and cancels its reader", async () => {
  let method: string | undefined;
  let cancelled = false;
  const service = new Service(async (_, init) => {
    method = init.method;
    return new Response(
      new ReadableStream<Uint8Array>({
        start(c) {
          for (const chunk of ['{}\n{"sess', 'ion":"n-a"}\n'])
            c.enqueue(new TextEncoder().encode(chunk));
        },
        cancel() {
          cancelled = true;
        },
      }),
    );
  });
  const notices = service.watch(new AbortController().signal);
  expect((await notices.next()).value).toBeNull();
  expect((await notices.next()).value).toBe("n-a");
  await notices.return(undefined);
  expect(method).toBe("POST");
  expect(cancelled).toBe(true);
});
test("concurrent notices across epochs deliver live options and every update once", async () => {
  const messages: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    if (body["after"] === undefined) return page([frame(1, update)]);
    if (body["after"] === 1)
      return page([frame(2, { event: "config_options", options: [{ id: "model" }] })], 4);
    if (body["after"] === 2)
      return page(
        [frame(3, update, session, "two"), frame(4, { event: "error", message: "failed" })],
        4,
      );
    return page([], 4);
  });
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  await Promise.all([line.changed(session), line.changed(session)]);
  expect(messages.filter((m) => m["type"] === "event")).toHaveLength(1);
  expect(messages.filter((m) => m["type"] === "config_options")).toHaveLength(1);
  expect(messages.filter((m) => m["type"] === "error")).toHaveLength(1);
});
test("history follows empty command pages to the current approval", async () => {
  const calls: Json[] = [];
  const line = client((body) => {
    calls.push(body);
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "approve")
      return { tag: "accepted", session, operation: body["operation"] };
    if (body["tag"] !== "history") return page([]);
    if (body["after"] === undefined) return { ...history, next: { position: 32 } };
    return {
      ...history,
      items: [
        {
          prompt: "op",
          text: "question",
          state: {
            tag: "running",
            approval: {
              tag: "approval",
              epoch: 2,
              sequence: 4,
              request: "q",
              question: "ask",
              options: ["yes"],
            },
          },
        },
      ],
    };
  });
  await line.connect(() => {});
  await line.bootstrap(session);
  await line.receive({
    type: "permission",
    session_id: session,
    request_id: "q",
    option_id: "yes",
  });
  expect(calls.find((c) => c["tag"] === "approve")).toMatchObject({
    session,
    epoch: 2,
    sequence: 4,
    request: "q",
    option: "yes",
  });
});
test("an ambiguous submit only looks up its receipt and a mixed attachment never becomes plain text", async () => {
  const calls: unknown[] = [];
  const line = client((body) => {
    calls.push(body["tag"]);
    if (body["tag"] === "list") return listing;
    throw new Error("cut");
  });
  await line.connect(() => {});
  const msg = { type: "submit", session_id: session, cmid: crypto.randomUUID(), text: "question" };
  await line.receive(msg);
  await line.receive(msg);
  await line.receive({ ...msg, cmid: "img", content: [{ type: "image", data: "x" }] });
  expect(calls).toEqual(["list", "prompt", "lookup"]);
});
test("only a definitive write refusal rejects an outbox item", async () => {
  for (const rule of [
    "outcome unknown, look up the same operation ID before acting",
    "still in progress",
    "not accepted: session held",
  ]) {
    const service = new Service(async () =>
      Response.json({ tag: "error", field: "operation", value: "", rule }, { status: 409 }),
    );
    const answer = await service.command({
      tag: "prompt",
      session,
      operation: "op",
      text: "hello",
    });
    expect(answer.tag).toBe(rule.startsWith("not accepted:") ? "refused" : "unknown");
  }
});
test("unknown and held prompts stay visible with their reason", async () => {
  const items = [
    { prompt: "one", text: "hold", state: { tag: "held", reason: "Check first" } },
    {
      prompt: "two",
      text: "uncertain",
      state: { tag: "unknown", attempt_id: "attempt", link: "lookup" },
    },
  ];
  const line = client((body) =>
    body["tag"] === "list" ? listing : body["tag"] === "history" ? { ...history, items } : page([]),
  );
  await line.connect(() => {});
  const snapshot = JSON.stringify(await line.bootstrap(session));
  expect(snapshot).toContain("Check first");
  expect(snapshot).toContain("uncertain");
  expect(snapshot).toContain("unconfirmed");
});
test("the heartbeat recovers lost notices over 20,000 positions and two epochs", async () => {
  const messages: Json[] = [];
  let count = 0;
  const line = new Matrix(
    new Service(async (path, init) => {
      if (path === "/v1/watch") {
        // The greeting and two successive heartbeats arrive in separate reads.
        // Adjacent list hints in one read intentionally trigger only one refresh.
        return new Response(
          new ReadableStream<Uint8Array>({
            start(controller) {
              for (let i = 0; i < 3; i++) controller.enqueue(new TextEncoder().encode("{}\n"));
              controller.close();
            },
          }),
        );
      }
      const body = parse(init.body);
      if (body["tag"] === "list")
        return Response.json({ ...listing, sessions: [{ ...summary, last: count }] });
      if (body["tag"] === "history")
        return Response.json({ ...history, summary: { ...summary, last: count } });
      const after = Number(body["after"] ?? 0);
      return Response.json(
        page(
          Array.from({ length: Math.min(128, count - after) }, (_, i) => {
            const pos = after + i + 1;
            return frame(pos, update, session, pos > 10000 ? "two" : "one");
          }),
          count,
        ),
      );
    }),
  );
  const { signal } = new AbortController();
  const notices = line.watch(signal);
  await notices.next();
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  count = 20000;
  // A service that cannot tell a sign of life from a change of the list.
  for (let i = 0; i < 2; i++) {
    const { value } = await notices.next();
    expect(value).toBeNull();
    await line.follow(null, signal);
  }
  await notices.return(undefined);
  const seq = messages
    .filter((m) => m["type"] === "event")
    .map((m) => object(m["envelope"])["seq"]);
  expect(seq.length).toBe(count);
  expect(seq.every((value, i) => value === i + 1)).toBe(true);
});
test("a hidden tail page keeps the last visible row reachable", async () => {
  const line = client((body) => {
    if (body["tag"] === "history") return history;
    if (body["before"] === 2) return page([frame(1, update)], 2);
    return page([frame(2, { event: "agent_session_id", agent_session_id: "worker" })], 2);
  });
  expect(await line.older(session, 3)).toMatchObject({
    reached_start: true,
    next_before_seq: null,
    events: [{ seq: 1, kind: "update" }],
  });
});

test("a fresh page checks the same operation and confirms only a matching receipt", async () => {
  const sent: Json[] = [];
  const saved = new Map<string, string>();
  const storage = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => {
      saved.set(key, value);
    },
  };
  const messages: Json[] = [];
  const operation = "op1";
  const message = { type: "submit", session_id: session, cmid: operation, text: "body" };
  const make = async () => {
    const line = new Matrix(
      new Service(async (_, init) => {
        const request = parse(init.body);
        if (request["tag"] === "list") return Response.json(listing);
        const receipt = {
          ...history,
          items: [
            {
              prompt: operation,
              text: "body",
              state: { tag: "waiting", reason: { tag: "queued" } },
            },
          ],
        };
        if (request["tag"] === "history") return Response.json(receipt);
        sent.push(request);
        if (request["tag"] === "prompt") throw new Error("cut");
        return Response.json({ tag: "lookup_result", operation, record: receipt });
      }),
      storage,
    );
    await line.connect((m) => messages.push(m));
    return line;
  };
  const previous = await make();
  const navigation = Promise.withResolvers<void>();
  const waiting = Promise.withResolvers<void>();
  previous.navigation = () => {
    waiting.resolve();
    return navigation.promise;
  };
  const outgoing = previous.receive(message);
  await Promise.race([waiting.promise, outgoing]);
  previous.close();
  navigation.resolve();
  await outgoing;
  expect(sent).toEqual([]);
  expect(saved.size).toBe(0);
  await (await make()).receive(message);
  await (await make()).receive({ ...message, text: "other" });
  await (await make()).receive(message);
  expect(sent.map((row) => row["tag"])).toEqual(["prompt", "lookup", "lookup"]);
  expect(messages.filter((m) => JSON.stringify(m["confirmed"]) === '["op1"]')).toHaveLength(1);
  expect([...saved.keys(), ...saved.values()].join(" ")).not.toContain("body");
});
test("an approval with the same request ID on two active entries cannot choose an epoch", async () => {
  const calls: unknown[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history")
      return {
        ...history,
        items: [1, 2].map((epoch) => ({
          prompt: "op" + String(epoch),
          text: "ask",
          state: {
            tag: "running",
            approval: {
              tag: "approval",
              epoch,
              sequence: 2,
              request: "q",
              question: "ask",
              options: ["yes"],
            },
          },
        })),
      };
    if (body["tag"] === "approve") calls.push(body);
    return page([]);
  });
  await line.connect(() => {});
  await line.bootstrap(session);
  await line.receive({
    type: "permission",
    session_id: session,
    request_id: "q",
    option_id: "yes",
  });
  expect(calls).toEqual([]);
});
const asking = async (id: string, options: readonly string[], request = id) => {
  const sent: Json[] = [];
  const out: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "approve") {
      sent.push(body);
      return { tag: "accepted", session, operation: body["operation"] };
    }
    if (body["tag"] !== "history") return page([]);
    const approval = {
      tag: "approval",
      epoch: 1,
      sequence: 2,
      request,
      question: "ask",
      options,
    };
    return {
      ...history,
      items: [{ prompt: "op", text: "ask", state: { tag: "running", approval } }],
    };
  });
  await line.connect((message) => out.push(message));
  await line.bootstrap(session);
  const errors = () => out.filter((m) => m["type"] === "error").map((m) => m["message"]);
  const choose = (option: string) =>
    line.receive({ type: "permission", session_id: session, request_id: id, option_id: option });
  return { sent, errors, choose };
};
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
      calls.push(body["tag"]);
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

test("a structured plan can clear the list, while malformed entries cannot replace it", () => {
  const project = (body: Json) => shown(session, frame(1, { event: "update", update: body }));
  const items = (entries: unknown) => ({ sessionUpdate: "plan_update", plan: { type: "items", planId: "p", entries } });
  const empty = { sessionUpdate: "plan", entries: [] };
  expect(project(items([]))).toEqual(project(empty));
  expect(project(items([{ content: 7 }]))).toEqual({ tag: "nothing" });
  const file = { sessionUpdate: "plan_update", plan: { type: "file", planId: "f", uri: "file:///fixture" } };
  expect(project(file)).toMatchObject({ envelope: { update: file } });
});

test("a fork question stays lookup-only across cuts and unrelated receipts", async () => {
  const operation = "review-fork";
  const calls: Json[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    calls.push(parse(init.body));
    const n = calls.length;
    if (n === 1 || n === 3 || n === 5)
      return Response.json({ tag: "error", field: "operation", rule: "never accepted", value: "" }, { status: 422 });
    if (n === 2) throw new Error("cut");
    const item = { prompt: n === 4 ? "another-operation" : operation, text: n === 4 ? "other" : "edited", state: { tag: "ended", reason: "done" } };
    return Response.json({ tag: "lookup_result", operation, record: { ...history, items: [item] } });
  }), undefined, 1);
  expect(await line.reviewOutcome(session, operation)).toBe("confirmed");
  expect(calls).toEqual(Array(6).fill({ tag: "lookup", session, operation }));
});

test("a reload during the busy pause may post the same operation, never an unknown one", async () => {
  const marks = new Map<string, string>();
  const calls: string[] = [];
  const first = Promise.withResolvers<void>();
  const open = async () => {
    const line = new Matrix(new Service(async (_, init) => {
      const req = parse(init.body);
      if (req["tag"] === "list") return Response.json(listing);
      calls.push(String(req["tag"]) + " " + String(req["operation"]));
      if (calls.length === 1) {
        first.resolve();
        return Response.json({ tag: "error", field: "session", value: session,
          rule: "not accepted: session busy, retry with the same operation ID" }, { status: 409 });
      }
      throw new Error("reply lost");
    }), { getItem: k => marks.get(k) ?? null, setItem: (k,v) => { marks.set(k,v); } }, 100, 100);
    await line.connect(() => {});
    return line;
  };
  const message = { type: "submit", session_id: session, cmid: "busy", text: "hello" };
  const one = await open();
  const posting = one.receive(message);
  await first.promise;
  await Bun.sleep(10);
  one.close();
  for (let i = 0; i < 2; i++) {
    const line = await open();
    await line.receive(message);
    line.close();
  }
  await posting;
  expect(calls).toEqual(["prompt busy", "prompt busy", "lookup busy"]);
});

test("claude_safety_tests: losing a side answer permits only a receipt read", async () => {
  const paths: string[] = [];
  const side = new SideQuestions(async (path) => {
    paths.push(path);
    if (path === "/v1/side") throw new Error("lost answer");
    return Response.json(paths.length === 1 ? { state: "ready", worker: "w" } :
      { state: "unclear", operation: "side", question: "Why?" });
  });
  // Even when the test endpoint offers side questions, it gets just one ask.
  side.reset(true, () => true);
  await side.probe(session, () => {});
  const events: Json[] = [];
  await side.ask(session, { request_id: "side", conversation_id: "c", question: "Why?" }, m => events.push(m));
  side.reset(false);
  expect(paths).toEqual(["/v1/side/read", "/v1/side", "/v1/side/read"]);
  expect(events[0]?.["event"]).toMatchObject({ kind: "error", message: expect.stringContaining("unknown") });
});

test("command receipts distinguish No, change course, Stop and approval without changing the offered decision",async()=>{
  const ids=["allow_once","decline","cancel"];
  const request=shown(session,frame(1,{event:"permission_request",request_id:"r",tool_call:{title:"Run command?"},
    options:ids.map(optionId=>({optionId,kind:optionId==="allow_once"?"allow_once":"reject_once"}))}));
  if(request.tag!=="envelope" || request.envelope.kind!=="permission_request" || !Array.isArray(request.envelope.options))
    throw new Error("missing request");
  for(const [i,id] of [...ids,null].entries()){
    const result=shown(session,frame(2,{event:"permission_resolved",request_id:"r",option_id:id}));
    if(result.tag!=="envelope" || result.envelope.kind!=="permission_resolved") throw new Error("missing decision");
    const receipt=result.envelope.option_id;
    expect(receipt?.startsWith("reject")).toBe(id!=="allow_once");
    if(id===null)continue;
    const choice=request.envelope.options[i].optionId;
    expect(receipt).toBe(choice);
    const {sent,choose}=await asking("r",ids);
    await choose(choice);
    expect(sent.map(m=>m["option"])).toEqual([id]);
  }
  const unoffered=await asking("r",["allow_once"]);
  await unoffered.choose("reject and cancel");
  expect(unoffered.sent).toEqual([]);
});

test("only the matching completed child tool retires a question without a rejection", async () => {
  const ask = (id: string, child: string, tool: string) => ({
    event: "permission_request", request_id: id, options: [{ optionId: "decline", kind: "reject_once" }],
    tool_call: { title: "Run", toolCallId: tool, _cowboy: { subagent: { sessionId: child } } },
  });
  const closed = (id: string, option: string | null = null) => ({
    event: "permission_resolved", request_id: id, option_id: option,
  });
  const done = { event: "update", update: {
    sessionUpdate: "cowboy_subagent", sessionId: "child",
    activity: [{ kind: "tool", id: "t", title: "Run", status: "completed" }],
  } };
  const events = [
    frame(1, ask("ran", "child", "t")), frame(2, ask("other", "sibling", "t")),
    frame(3, ask("stopped", "child", "other")), frame(4, done),
    frame(5, closed("ran")), frame(6, closed("other")), frame(7, closed("stopped")),
    frame(8, ask("ran", "child", "t")), frame(9, closed("ran")),
    frame(10, ask("old", "child", "t")), frame(11, done, session, "two"), frame(12, closed("old")),
    frame(13, ask("decision", "child", "t")), frame(14, done), frame(15, closed("decision", "decline")),
  ];
  const updates: Json[] = [];
  let last = 3;
  const live = client(body => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    return page(events.slice(Number(body["after"] ?? 0), last), last);
  });
  await live.connect(message => updates.push(message));
  await live.bootstrap(session);
  for (last of [4, 5]) await live.changed(session);
  expect(updates.filter(m => m["type"] === "event").at(-1)?.["envelope"])
    .toMatchObject({ kind: "permission_resolved", request_id: "ran", option_id: "child tool completed" });
  live.close();

  const read = (split: number) => client(body => {
    if (body["tag"] === "history") return history;
    return page(body["before"] === split + 1 ? events.slice(0, split) : events.slice(split), events.length);
  });
  for (const split of [0, 3, 4]) {
    const previous = await read(split).older(session, 16);
    const rows = previous["events"];
    if (!Array.isArray(rows)) throw new Error("missing events");
    expect(rows.map(object).filter(e => e["kind"] === "permission_resolved").map(e => e["option_id"]))
      .toEqual(["child tool completed", ...Array<string>(4).fill("rejected (cancelled)"), "reject once"]);
  }
});

test("the desktop's exact form decline id survives projection across pages", async () => {
  const request = forms[0]?.request;
  if (!request) throw new Error("missing recorded request");
  const line = client(body => page(body["before"] === 2 ? [frame(1, request)] :
    [frame(2, { event: "permission_resolved", request_id: request.request_id, option_id: "decline" })], 2));
  expect((await line.older(session, 3))["events"]).toMatchObject([{ kind: "permission_resolved", option_id: "decline" }]);
});

test("legacy posted entries are looked up and stale waiting entries stay with the person", async () => {
  for (const saved of ["1", "2", "waiting:" + "a".repeat(24)]) {
    const sent: unknown[] = [];
    const messages:Json[]=[];
    const line=new Matrix(new Service(async (_,init)=>{
      const q=parse(init.body);
      if(q["tag"]==="list") return Response.json(listing);
      if(q["tag"]==="history") return Response.json(history);
      sent.push(q["tag"]);
      return Response.json({tag:"error",field:"operation",rule:"never accepted",value:""},{status:409});
    }),{getItem:()=>saved,setItem:()=>{throw new Error("relabelled");}});
    line.ledger=()=>"b".repeat(24);
    await line.connect(m=>messages.push(m));
    await line.receive({type:"submit",session_id:session,cmid:"old",text:"original"});
    line.close();
    expect(sent).toEqual(saved.startsWith("waiting:")?[]:["lookup"]);
    expect(messages.some(m=>m["outcome"]==="rejected")).toBe(false);
    if(saved.startsWith("waiting:"))expect(JSON.stringify(messages)).toContain("restored");
  }
});

test("activity requires a project even with an available worker and respects a refusal for that attempt", async () => {
  const row = (attempt_id: string, project?: string) => ({
    ...summary, project, worker: { state: "available", attempt_id },
  });
  let current = row("first");
  const line = client(() => ({ tag: "listing", sessions: [current] }));
  await line.connect(() => {});
  expect(line.hasWorker(session)).toBe(false);
  current = row("second", "demo");
  await line.connect(() => {});
  expect(line.hasWorker(session)).toBe(true);
  const read = line.activityRead(session, async () => new Response(null, { status: 403 }));
  expect((await read("/v1/activity", {})).status).toBe(403);
  expect(line.hasWorker(session)).toBe(false);
  current = row("third", "demo");
  await line.connect(() => {});
  await read("/v1/activity", {});
  expect(line.hasWorker(session)).toBe(true);
});

for (const status of [403, 503, 200]) {
  test("a list without worker detail preserves activity pauses and idle Machines after " + status, async () => {
    const row = { ...summary, project: "demo" };
    const worker = { state: "available", attempt_id: "first" };
    const line = new Matrix(new Service(async (_, init) => Response.json(
      parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] }
        : { ...history, summary: { ...row, worker }, queue: { prompts: [] } },
    )));
    await line.connect(() => {});
    await line.changed(session);
    let machines = 0;
    line.refreshMachines = () => { machines++; };
    let reads = 0;
    const poll = () => line.activityRead(session, async () => {
      reads++;
      return new Response(null, { status });
    })("/v1/activity", {});
    await poll();
    for (let i = 0; i < 3; i++) {
      await line.refresh(new AbortController().signal);
      await line.changed(session);
      await poll();
    }
    expect(reads).toBe(status === 200 ? 4 : 1);
    expect(machines).toBe(0);
    worker.attempt_id = "second";
    await line.changed(session);
    expect(machines).toBe(1);
    await poll();
    expect(reads).toBe(status === 200 ? 5 : 2);
    line.close();
  });
}

test("the page hears that the service answers before the open conversations are read", async () => {
  let row: Json = summary;
  let cut = false;
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") {
      if (cut) return new Promise<Response>(() => {});
      return Response.json({ events: [], first: 0, last: 0 });
    }
    return Response.json(parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] } : { ...history, summary: row });
  }));
  const seen: unknown[] = [];
  await line.connect((message) => { seen.push(message["type"]); });
  await line.bootstrap(session);
  row = { ...summary, last: 4, changed_ms: 9 };
  cut = true;
  seen.length = 0;
  const answered = Promise.withResolvers<void>();
  line.refresh(new AbortController().signal, answered.resolve).catch(() => undefined);
  await answered.promise;
  expect(seen).toContain("sessions");
  line.close();
});

test("an accepted text stays with the page until the conversation shows it", async () => {
  for (const state of [{ tag: "sending", attempt_id: "a" }, { tag: "waiting", reason: { tag: "queued" } }]) {
    const events: unknown[] = [];
    const items = [{ prompt: "op", text: "body", state }];
    const line = new Matrix(new Service(async (path, init) => {
      if (path === "/v1/transcript")
        return Response.json({ events: events.slice(Number(parse(init.body)["after"] ?? 0)), first: Math.min(1, events.length), last: events.length });
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json(listing);
      if (body["tag"] === "history") return Response.json({ ...history, items });
      return Response.json({ tag: "accepted", operation: "op", session });
    }), { getItem: () => null, setItem: () => undefined });
    const order: string[] = [];
    await line.connect((message) => {
      const envelope = message["envelope"];
      if (record(envelope) && envelope["cmid"] === "op") order.push("shown");
      if (String(message["state"]).startsWith("queue:")) {
        const value = message["value"];
        if (record(value) && value["saving"] === true) {
          expect(message["confirmed"]).toEqual([]);
          order.push("saving");
        } else {
          order.push(JSON.stringify(message["confirmed"]) === '["op"]' ? "confirmed" : "open");
        }
      }
    });
    await line.bootstrap(session);
    order.length = 0;
    await line.receive({ type: "submit", session_id: session, cmid: "op", text: "body" });
    // A row in the queue is on the screen already.
    expect(order).toEqual(["saving", state.tag === "sending" ? "open" : "confirmed"]);
    if (state.tag === "sending") {
      events.push({ ...frame(1, { event: "update", update: { sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "body" } } }), prompt: "op" });
      await line.changed(session);
      expect(order).toEqual(["saving", "open", "shown", "confirmed"]);
      // Once is enough.
      await line.changed(session);
      expect(order.filter((it) => it === "confirmed")).toHaveLength(1);
    }
    line.close();
  }
});

test("the status of a command stays as its program reported it", async () => {
  const failure = "Command failed to run: connecting to sandbox server: exit status 1 (sandbox setup: exec /proc/self/exe: no such file or directory).";
  for (const [provider, status] of [["antigravity", "completed"], ["codex", "completed"]]) {
    const events: unknown[] = [];
    const row = { ...summary, provider };
    const line = new Matrix(new Service(async (path, init) => {
      if (path === "/v1/transcript")
        return Response.json({ events: events.slice(Number(parse(init.body)["after"] ?? 0)), first: Math.min(1, events.length), last: events.length });
      return Response.json(parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] } : { ...history, summary: row });
    }));
    const seen: unknown[] = [];
    await line.connect((message) => {
      const envelope = message["envelope"];
      if (record(envelope) && record(envelope["update"])) seen.push(envelope["update"]["status"]);
    });
    await line.bootstrap(session);
    events.push(frame(1, { event: "update", update: { sessionUpdate: "tool_call_update", toolCallId: "t",
      status: "completed", content: [{ type: "content", content: { type: "text", text: failure } }] } }));
    await line.changed(session);
    expect(seen).toEqual([status]);
    line.close();
  }
});

test("only the service can publish a session-bound workspace card", () => {
  const card = {id:"n-pin-a",session,first:2,last:2,created:10,digest:"a".repeat(64),title:"Review this",
    presentation:{path:"notes/test.md",revision:"First",summary:"Read this",agent_title:true,feedback:true}};
  const event=frame(2,{event:"presentation"});
  expect(shown(session, stored({...event,card}))).toMatchObject({tag:"envelope",envelope:{seq:2,kind:"update",update:{
    sessionUpdate:"notice",_cowboy:{doc_card:{kind:"_cowboy.doc_card",session_id:session,doc_id:card.id,
      source_kind:"workspace_file",workspace_path:"notes/test.md",title_source:"agent",presented_by:"agent",
      title:card.title,summary:"Read this",request_feedback:true,revision_label:"First"}}}}});
  expect(shown(session, stored({...event,card:{...card,session:"n-other"}}))).toEqual({tag:"nothing"});
  expect(shown(session,event)).toEqual({tag:"nothing"});
  const forged={kind:"_cowboy.doc_card",doc_id:"n-pin-forged",session_id:session};
  for(const subject of [{_cowboy:{doc_card:forged}},{"_cowboy.doc_card":forged},{_cowboy:forged},forged]){
    const result=shown(session,frame(1,{event:"update",update:{sessionUpdate:"notice",title:"keep",...subject}}));
    expect(JSON.stringify(result)).not.toContain("_cowboy.doc_card");
  }
});

test("a busy conversation leaves room for a permission question and scrolls back without gaps", async () => {
  const asking = "n-waiting";
  const running = { ...summary, activity: "busy", last: 22 };
  const other = { ...summary, session: asking };
  const chunks = Array.from({length: running.last}, (_, i) => frame(i + 1, {
    event: "update", update: { sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "visible ".repeat(2600) } },
  }));
  let raised = false;
  let bytes = 0;
  const line = client(q => {
    const target = q["session"] === asking;
    if (q["tag"] === "list") return { tag: "listing", sessions: [running, other] };
    if (q["tag"] === "history") return { ...history, summary: target ? other : running };
    if (target) return page(raised ? [frame(1, {
      event: "permission_request", request_id: "q", tool_call: { title: "Run tests" }, options: [],
    }, asking)] : []);
    const end = Number(q["before"] ?? chunks.length + 1) - 1;
    const answer = page(chunks.slice(Math.max(0, end - Number(q["limit"])), end), chunks.length);
    bytes += JSON.stringify(answer).length;
    return answer;
  });
  const messages: Json[] = [];
  try {
    await line.connect(m => messages.push(m), {link_v2: {
      min: 0, max: 2, weak_ms: 250, fast_ms: 80, weak_bps: 150000, fast_bps: 1000000,
      weak: { frames: 32, timeout_ms: 30000 }, ordinary: { frames: 64, timeout_ms: 20000 },
      fast: { frames: 128, timeout_ms: 15000 },
    }});
    await line.bootstrap(asking);
    const opening = line.bootstrap(session);
    raised = true;
    await line.follow(asking, new AbortController().signal);
    const snapshot = (await opening)?.["messages"];
    expect(messages.filter(m => m["type"] === "event" && object(m["envelope"])["kind"] === "permission_request"))
      .toHaveLength(1);
    // At 35 KB/s reserve three of the five seconds for round trips and the notice.
    expect(bytes).toBeLessThan(70_000);
    if (!Array.isArray(snapshot)) throw Error("missing snapshot");
    const tail = object(snapshot[0])["events"];
    if (!Array.isArray(tail) || !tail.length) throw Error("missing text");
    const earlier = (await line.older(session, Number(object(tail[0])["seq"])))["events"];
    if (!Array.isArray(earlier)) throw Error("missing history");
    expect([...earlier, ...tail].map(e => object(e)["seq"])).toEqual(chunks.map(c => c.position));
  } finally {
    line.close();
  }
});

test("opening follows an active permission before the saved tail", async () => {
  const line = client(body => {
    if (body["tag"] === "history") return {...history,items:[{prompt:"op",text:"question",
      state:{tag:"running",approval:{tag:"approval",epoch:2,sequence:4,request:"q",question:"ask",options:["yes"]}}}]};
    if (body["before"] === 2) return page([frame(1,{event:"permission_request",request_id:"q",
      tool_call:{toolCallId:"a"},options:[{optionId:"yes"}]})],2);
    return page([frame(2,update)],2);
  });
  const result = await line.bootstrap(session,undefined,undefined,true);
  const snapshot = (result?.["messages"] as Json[])[0];
  expect(snapshot?.["events"]).toMatchObject([{kind:"permission_request",request_id:"q"},{seq:2}]);
});

test("tail overlap restores exactly one copy and cannot cross sign-in or ledger", async () => {
  const old = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const entries = new Map<string,string>();
  Object.defineProperty(globalThis,"sessionStorage",{ configurable:true,value:{
    getItem:(k:string)=>entries.get(k),setItem:(k:string,v:string)=>entries.set(k,v),
    removeItem:(k:string)=>entries.delete(k),
  }});
  try {
    let owner = "one";
    const events = [frame(1,update),frame(2,update)];
    const hints: (string|null)[] = [];
    const service = new Service(async (_,init) => {
      hints.push(new Headers(init.headers).get("matrix-tail"));
      if (hints.length === 2) return Response.json({...page([events[1]],2),reuse:1});
      if (hints.length === 3) return Response.json({...page([],2),reuse:3});
      return Response.json(page(events.slice(0,1)));
    },undefined,undefined,undefined,undefined,undefined,()=>owner);
    await service.transcript(session,{});
    expect((await service.transcript(session,{})).events).toEqual(events);
    await expect(service.transcript(session,{})).rejects.toThrow();
    owner = "two";
    await service.transcript(session,{});
    expect(hints[0]).toBeNull();
    expect(hints[1]).toBe("1-1:"+createHash("sha256").update(JSON.stringify(events.slice(0,1))).digest("hex"));
    expect(hints[3]).toBeNull();
  } finally {
    if (old) Object.defineProperty(globalThis,"sessionStorage",old);
    else Reflect.deleteProperty(globalThis,"sessionStorage");
  }
});

test("only confirmed attachments count while a prompt waits, and a refusal clears progress", async () => {
  const other = Promise.withResolvers<void>();
  const seen: unknown[] = [];
  const line: Matrix = new Matrix(
    new Service(async (path, init) => {
      if (init.method !== "PUT") return Response.json(listing);
      seen.push(line.uploadProgress(session, "photos"));
      // Hold the other lane while the first gets a receipt and starts the last file.
      if (seen.length === 2) await other.promise;
      else if (seen.length === 3) {
        other.resolve();
        return new Response(null, { status: 413 });
      }
      return Response.json({ digest: path.split("/").at(-1), bytes: 1, media: "image/png" });
    }),
  );
  await line.connect(() => {}, { uploads: true });
  await line.receive({
    type: "submit", session_id: session, cmid: "photos", text: "look",
    content: ["YQ==", "Yg==", "Yw=="].map(data => ({ type: "image", data, mimeType: "image/png" })),
  });
  expect(seen).toEqual([{ done: 0, total: 3 }, { done: 0, total: 3 }, { done: 1, total: 3 }]);
  expect(line.uploadProgress(session, "photos")).toBeUndefined();
  line.close();
});
